import { execFileSync } from "node:child_process";
import { readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";

// Preserve notices in the downloadable offline artifact. Many packages
// share a license verbatim, so group them by the actual text.
export function notices(root) {
  const { packages } = JSON.parse(
    execFileSync(
      "cargo",
      [
        "metadata",
        "--format-version",
        "1",
        "--locked",
        "--filter-platform",
        "wasm32-unknown-unknown",
        "--no-default-features",
        "--features",
        "browser",
      ],
      { cwd: root, encoding: "utf8", maxBuffer: 16 * 1024 * 1024 },
    ),
  );
  const texts = new Map();
  const add = (label, text) => {
    const key = text.trim().replaceAll("\r\n", "\n");
    if (!texts.has(key)) texts.set(key, []);
    texts.get(key).push(label);
  };
  const read = (path) => readFileSync(path, "utf8");
  add("DejaVu Sans and DejaVu Sans Mono · 2.37", read(join(root, "web/fonts/LICENSE.txt")));
  add("OpenPBR sheen · LTC data", read(join(root, "src/trace/openpbr/LTC-LICENSE.txt")));
  const apache = packages.find((p) => p.name === "wgpu");
  for (const pkg of packages) {
    const dir = dirname(pkg.manifest_path);
    const files = readdirSync(dir, { withFileTypes: true }).filter(
      (f) => f.isFile() && /^(COPYING|LICEN[SC]E|NOTICE|COPYRIGHT|UNLICENSE)/i.test(f.name),
    );
    const id = pkg.name + " " + pkg.version + " · " + pkg.license;
    if (files.length) {
      for (const file of files) add(id, read(join(dir, file.name)));
    } else if (pkg.license.includes("Apache-2.0")) {
      add(id, read(join(dirname(apache.manifest_path), "LICENSE.APACHE")));
    } else throw new Error("No license text for " + id);
  }
  return [...texts]
    .map(([text, labels]) => labels.join("\n") + "\n\n" + text)
    .join("\n\n")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;");
}
