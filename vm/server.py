#!/usr/bin/env python3
"""Bridge between this machine and the test runner inside the WinBoat VM.

Windows caches the listing of the shared folder, so the VM cannot poll it for
new commands. Instead the runner polls this server over HTTP:

  GET  /runner        the PowerShell runner loop (start it once in the VM)
  GET  /next          oldest queued command from vm/in as "name\\nscript", or 204
  POST /done/<name>   output of that command; written to vm/out/<name>.txt
  GET  /file/<path>   a file under ~/Metaballs (fresh builds)
  POST /put/<name>    save the body as vm/out/<name> (screenshots, logs)

It listens only on the Docker bridge address, so only local containers reach it.
Start:  python3 vm/server.py [address] [port]     (default 172.18.0.1 5390)
"""
import os, re, sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
IN, OUT = os.path.join(HERE, "in"), os.path.join(HERE, "out")
ADDR = sys.argv[1] if len(sys.argv) > 1 else "172.18.0.1"
PORT = int(sys.argv[2]) if len(sys.argv) > 2 else 5390
SAFE = re.compile(r"^[A-Za-z0-9._-]+$")

RUNNER = r'''
$u = 'http://%s:%d'
Write-Host "Metaballs test runner: polling $u (close this window to stop)"
while ($true) {
  try {
    $r = Invoke-WebRequest -UseBasicParsing "$u/next"
    if ($r.StatusCode -eq 200) {
      $name, $script = $r.Content -split "`n", 2
      Write-Host "running $name"
      # A child scope, so a test script cannot overwrite the runner's own variables.
      $out = try { & ([scriptblock]::Create($script)) *>&1 | Out-String } catch { $_ | Out-String }
      Invoke-WebRequest -UseBasicParsing -Method Post -Body ([Text.Encoding]::UTF8.GetBytes($out)) "$u/done/$name" | Out-Null
    } else { Start-Sleep -Milliseconds 300 }
  } catch { Start-Sleep -Seconds 2 }
}
''' % (ADDR, PORT)


class Handler(BaseHTTPRequestHandler):
    def reply(self, code, body=b"", ctype="text/plain; charset=utf-8"):
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == "/runner":
            return self.reply(200, RUNNER.encode())
        if self.path == "/next":
            names = sorted(n for n in os.listdir(IN) if n.endswith(".ps1"))
            if not names:
                return self.reply(204)
            path = os.path.join(IN, names[0])
            with open(path, "rb") as f:
                script = f.read()
            os.rename(path, path + ".running")
            return self.reply(200, names[0][:-4].encode() + b"\n" + script)
        if self.path.startswith("/file/"):
            path = os.path.realpath(os.path.join(ROOT, self.path[6:]))
            if not path.startswith(ROOT + os.sep) or not os.path.isfile(path):
                return self.reply(404)
            with open(path, "rb") as f:
                return self.reply(200, f.read(), "application/octet-stream")
        self.reply(404)

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        kind, _, name = self.path.lstrip("/").partition("/")
        if not SAFE.match(name) or kind not in ("done", "put"):
            return self.reply(400)
        if kind == "put":
            with open(os.path.join(OUT, name), "wb") as f:
                f.write(body)
            return self.reply(200)
        with open(os.path.join(OUT, name + ".txt"), "wb") as f:
            f.write(body)
        try:
            os.remove(os.path.join(IN, name + ".ps1.running"))
        except OSError:
            pass
        open(os.path.join(OUT, name + ".done"), "w").close()
        self.reply(200)

    def log_message(self, *args):
        pass


if __name__ == "__main__":
    os.makedirs(IN, exist_ok=True)
    os.makedirs(OUT, exist_ok=True)
    print(f"listening on http://{ADDR}:{PORT}", flush=True)
    ThreadingHTTPServer((ADDR, PORT), Handler).serve_forever()
