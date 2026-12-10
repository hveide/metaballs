Command channel into the WinBoat VM, for testing the Windows build. See the
"Testing" section of ../README.md.

- `server.py`  HTTP bridge; runs inside the WinBoat container
- `run.sh`     run PowerShell in the VM from Linux
- `lib.ps1`    helpers used by test commands (fetch the build, screenshot, status)
- `in/`, `out/` queue and results
