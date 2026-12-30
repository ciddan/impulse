// Build the native Windows app and its installer.
//
//   node packaging/windows/package.mjs [--version 9.9.9]
//
// The app isn't a Tauri app, but Tauri's installer builder makes its installer, so that
// it can replace Impulse 1.x: same product name, folder, shortcuts and update options.
// With TAURI_SIGNING_PRIVATE_KEY set, the installer is signed for updates.
//
// Another version is for rehearsing an update. The result is in target/windows-app/dist.

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { parseArgs } from "node:util";

const { values: options } = parseArgs({
	options: { version: { type: "string" } },
});

const root = path.resolve(import.meta.dirname, "../..");
const target = path.join(root, "target/windows-app");
const release = path.join(target, "release");
const stage = path.join(target, "stage");
const dist = path.join(target, "dist");
const program = "impulse-winui.exe";

const manifest = path.join(root, "crates/impulse-winui/Cargo.toml");
const own = fs.readFileSync(manifest, "utf8").match(/^version = "(.+)"/m)[1];
const version = options.version ?? own;

for (const dir of [stage, dist]) {
	fs.rmSync(dir, { recursive: true, force: true });
	fs.mkdirSync(dir, { recursive: true });
}

// A folder of its own, so that everything next to the program belongs to it.
execFileSync(
	"cargo",
	["build", "--release", "--locked", "-p", "impulse-winui", "--features", "bundled"],
	{
		cwd: root,
		stdio: "inherit",
		env: { ...process.env, CARGO_TARGET_DIR: target, IMPULSE_VERSION: version },
	},
);

const cargosOwn = new Set(["build", "deps", "examples", "incremental", program]);
const runtime = fs
	.readdirSync(release, { recursive: true, withFileTypes: true })
	.filter((entry) => entry.isFile())
	.map((entry) => path.relative(release, path.join(entry.parentPath, entry.name)))
	.filter((file) => {
		const first = file.split(path.sep)[0];
		return !cargosOwn.has(first) && !first.startsWith(".") && !/\.(d|pdb)$/.test(file);
	})
	.sort();
if (!runtime.some((file) => file.toLowerCase() === "microsoft.ui.xaml.dll")) {
	throw new Error("the Windows App Runtime isn't next to the program");
}

const slashes = (file) => file.replaceAll("\\", "/");
// Impulse compares this with the list of the version before, and removes the rest.
const list = path.join(stage, "files.txt");
fs.writeFileSync(list, [...runtime, "files.txt"].map((file) => `${slashes(file)}\n`).join(""));

const resources = { [slashes(list)]: "files.txt" };
for (const file of runtime) resources[slashes(path.join(release, file))] = slashes(file);

const icons = slashes(path.join(root, "src-tauri/icons"));
const { plugins } = JSON.parse(
	fs.readFileSync(path.join(root, "src-tauri/tauri.conf.json"), "utf8"),
);
const config = {
	productName: "Impulse",
	version,
	identifier: "com.ciddan.impulse",
	build: {},
	app: { windows: [] },
	plugins: {
		updater: {
			endpoints: plugins.updater.endpoints,
			pubkey: process.env.IMPULSE_UPDATE_KEY ?? plugins.updater.pubkey,
		},
	},
	bundle: {
		active: true,
		targets: ["nsis"],
		createUpdaterArtifacts: Boolean(process.env.TAURI_SIGNING_PRIVATE_KEY),
		icon: [`${icons}/32x32.png`, `${icons}/icon.ico`],
		resources,
		windows: {
			// It doesn't use WebView2.
			webviewInstallMode: { type: "skip" },
			nsis: {
				installerHooks: slashes(path.join(root, "packaging/windows/hooks.nsh")),
				installMode: "currentUser",
			},
		},
	},
};
fs.writeFileSync(path.join(stage, "tauri.conf.json"), JSON.stringify(config, null, "\t"));

// The builder wants a Cargo project, for the name of the program.
fs.mkdirSync(path.join(stage, "src"));
fs.writeFileSync(path.join(stage, "src/main.rs"), "fn main() {}\n");
fs.writeFileSync(
	path.join(stage, "Cargo.toml"),
	`[package]\nname = "impulse"\nversion = "${version}"\nedition = "2021"\n\n[workspace]\n`,
);
fs.mkdirSync(path.join(stage, "target/release"), { recursive: true });
fs.copyFileSync(path.join(release, program), path.join(stage, "target/release/impulse.exe"));

const tauri = path.join(root, "node_modules/@tauri-apps/cli/tauri.js");
const env = { ...process.env };
delete env.CARGO_TARGET_DIR;
execFileSync(
	process.execPath,
	// Without patching, which is for telling Tauri apps how they were installed.
	[tauri, "bundle", "--bundles", "nsis", "--no-binary-patching"],
	{ cwd: stage, stdio: "inherit", env },
);

const made = path.join(stage, "target/release/bundle/nsis");
for (const file of fs.readdirSync(made)) {
	fs.copyFileSync(path.join(made, file), path.join(dist, file));
	console.log(path.join(dist, file));
}
