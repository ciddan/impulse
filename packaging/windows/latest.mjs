// Write latest.json, which is where Impulse looks for a new version.
//
//   node packaging/windows/latest.mjs <folder with the installer> <address of its files>

import fs from "node:fs";
import path from "node:path";

const [folder, address] = process.argv.slice(2);
const signatures = fs.readdirSync(folder).filter((file) => file.endsWith("-setup.exe.sig"));
if (!address || signatures.length !== 1) {
	throw new Error("give a folder with one signed installer, and an address");
}
const installer = signatures[0].replace(/\.sig$/, "");
const version = installer.match(/^Impulse_(.+)_x64-setup\.exe$/)[1];
const entry = {
	signature: fs.readFileSync(path.join(folder, signatures[0]), "utf8").trim(),
	url: `${address}/${installer}`,
};
const latest = {
	version,
	notes: "",
	pub_date: new Date().toISOString(),
	// Impulse 1.x looks for the second when it doesn't know how it was installed.
	platforms: { "windows-x86_64-nsis": entry, "windows-x86_64": entry },
};
fs.writeFileSync(path.join(folder, "latest.json"), `${JSON.stringify(latest, null, "\t")}\n`);
console.log(`latest.json for ${version}`);
