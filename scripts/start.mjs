import { spawnSync } from "node:child_process";

const variant = process.env.ZIHUAN_VARIANT ?? "cpu";
const features = {
  cpu: null,
  cuda: "candle-cuda",
  metal: "candle-metal",
};

if (!(variant in features)) {
  console.error("Unsupported ZIHUAN_VARIANT. Use cpu, cuda, or metal.");
  process.exit(1);
}

const pnpm = process.platform === "win32" ? "pnpm.cmd" : "pnpm";
const frontend = spawnSync(pnpm, ["--dir", "webui", "build"], { stdio: "inherit" });
if (frontend.error) {
  console.error(frontend.error.message);
  process.exit(1);
}
if (frontend.status !== 0) process.exit(frontend.status ?? 1);

const cargoArgs = ["run", "-p", "zihuan_service", "--bin", "zihuan_next"];
if (features[variant]) cargoArgs.push("--features", features[variant]);
const appArgs = process.argv.slice(2);
if (appArgs.length > 0) cargoArgs.push("--", ...appArgs);

const cargo = spawnSync("cargo", cargoArgs, { stdio: "inherit" });
if (cargo.error) {
  console.error(cargo.error.message);
  process.exit(1);
}
process.exit(cargo.status ?? 1);
