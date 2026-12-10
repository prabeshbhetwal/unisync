// Run from any directory after updating the repository design system.
import { copyFile, readFile, writeFile } from "node:fs/promises";
const root = new URL("../../../", import.meta.url);
const at = (path) => new URL(path, root);
const tokens = JSON.parse(await readFile(at("design/tokens.json"), "utf8"));
function declarations(object, prefix = "") {
  return Object.entries(object).flatMap(([name, value]) => {
    const key = prefix ? prefix + "-" + name : name;
    return typeof value === "object"
      ? declarations(value, key)
      : ["  --" + key + ": " + value + ";"];
  });
}
const blocks = [
  "/* Generated from design/tokens.json by apps/web/scripts/sync-design.mjs */",
];
for (const mode of ["light", "dark"]) {
  const variables = declarations(tokens.color[mode]);
  for (const [name, palette] of Object.entries(tokens.accent.palettes)) {
    variables.push("  --swatch-" + name + ": " + palette[mode].solid + ";");
    variables.push("  --swatch-on-" + name + ": " + palette[mode].onSolid + ";");
  }
  variables.push(
    ...declarations(
      Object.fromEntries(
        Object.entries(tokens.elevation.levels).map(([name, level]) => [
          name,
          level.shadow[mode],
        ]),
      ),
      "shadow",
    ),
  );
  const selector = '[data-theme="' + mode + '"]';
  blocks.push(
    (mode === "light" ? ":root, " : "") +
      selector +
      " {\n" +
      variables.join("\n") +
      "\n}",
  );
  for (const [name, palette] of Object.entries(tokens.accent.palettes))
    blocks.push(
      (mode === "light" && name === "indigo" ? ":root, " : "") +
        selector +
        '[data-accent="' +
        name +
        '"] {\n' +
        declarations(palette[mode], "accent").join("\n") +
        "\n}",
    );
}
for (const [css, icon] of [
  ["apps/web/src/design.css", "apps/web/public/icon.svg"],
  ["apps/extension/design.css", "apps/extension/icons/icon.svg"],
]) {
  await writeFile(at(css), blocks.join("\n\n") + "\n");
  await copyFile(at("assets/icon.svg"), at(icon));
}

// Ship the shared clipboard model with the standalone MV3 package.
import ts from "typescript";
const source = await readFile(at("apps/web/src/clips.ts"), "utf8");
const { outputText } = ts.transpileModule(source, {
  compilerOptions: {
    target: ts.ScriptTarget.ES2022,
    module: ts.ModuleKind.ESNext,
  },
});
await writeFile(
  at("apps/extension/clipboard.js"),
  "// Generated from apps/web/src/clips.ts by sync-design.mjs.\n" + outputText,
);
