import { spawnSync } from "node:child_process";

const variant = process.env.ZIHUAN_VARIANT ?? "cpu";
const isWindows = process.platform === "win32";
const allowedVariants = isWindows ? ["cpu", "cuda"] : process.platform === "darwin" ? ["cpu", "metal"] : ["cpu", "cuda"];

if (!allowedVariants.includes(variant)) {
  console.error(`Unsupported ZIHUAN_VARIANT '${variant}'. Use one of: ${allowedVariants.join(", ")}`);
  process.exit(1);
}

const command = isWindows ? "powershell.exe" : "bash";
const args = isWindows
  ? ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "build.ps1", "-Variant", variant]
  : ["build.sh", variant];
const result = spawnSync(command, args, { stdio: "inherit", shell: false });

if (result.error) {
  console.error(result.error.message);
  process.exit(1);
}

process.exit(result.status ?? 1);
