import { spawnSync } from "node:child_process";

const isWindows = process.platform === "win32";
const python = isWindows ? "py" : "python3";
const args = ["-B", ...process.argv.slice(2)];
if (isWindows) args.unshift("-3");
const result = spawnSync(python, args, { stdio: "inherit" });
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;
