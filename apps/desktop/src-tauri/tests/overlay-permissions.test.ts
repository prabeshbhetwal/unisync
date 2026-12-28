import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import ts from "typescript";

const sourceRoot = resolve(
  process.env.UNISYNC_OVERLAY_UI_SOURCE ?? join(import.meta.dir, "../../src"),
);
const permissionFile = readFileSync(
  join(import.meta.dir, "../permissions/desktop-commands.toml"),
  "utf8",
);

const overlays = [
  ["quick-overlay", "QuickOverlayHost.tsx", "QuickOverlayHost"],
  ["ambient-hud", "AmbientHud.tsx", "AmbientHudWindow"],
  ["shelf-popover", "ShelfPopover.tsx", "ShelfPopoverWindow"],
] as const;
const apiPath = join(sourceRoot, "api.ts");
const program = ts.createProgram(
  [apiPath, ...overlays.map(([, entry]) => join(sourceRoot, entry))],
  { noLib: true, types: [], jsx: ts.JsxEmit.Preserve, moduleResolution: ts.ModuleResolutionKind.Bundler },
);
const checker = program.getTypeChecker();

function visit(node: ts.Node, callback: (node: ts.Node) => void) {
  callback(node);
  node.forEachChild(child => visit(child, callback));
}

function directInvoke(node: ts.Node): string | undefined {
  if (!ts.isCallExpression(node) || !ts.isIdentifier(node.expression)) return;
  if (!["invoke", "invokeWithFallback"].includes(node.expression.text)) return;
  const name = node.arguments[0];
  if (name && ts.isStringLiteral(name)) return name.text;
}

const api = new Map<string, string[]>();
visit(program.getSourceFile(apiPath)!, node => {
  if (!ts.isVariableDeclaration(node) || node.name.getText() !== "api") return;
  if (!node.initializer || !ts.isObjectLiteralExpression(node.initializer)) return;
  for (const property of node.initializer.properties) {
    if (!property.name) continue;
    const commands: string[] = [];
    visit(property, child => {
      const command = directInvoke(child);
      if (command) commands.push(command);
    });
    api.set(property.name.getText(), commands);
  }
});

function reachableCommands(entry: string, component: string): Set<string> {
  const visited = new Set<ts.Node>();
  const commands = new Set<string>();
  function read(declaration: ts.Node) {
    const path = resolve(declaration.getSourceFile().fileName);
    if (visited.has(declaration) || path === apiPath || !path.startsWith(sourceRoot)) return;
    visited.add(declaration);
    visit(declaration, node => {
      if (
        ts.isPropertyAccessExpression(node) &&
        ts.isIdentifier(node.expression) &&
        node.expression.text === "api"
      ) {
        const method = node.name.text;
        expect(api.has(method)).toBe(true);
        for (const command of api.get(method) ?? []) commands.add(command);
      }
      const direct = directInvoke(node);
      // The shared privacy hook exposes a main-window-only toggle. Overlays only read it.
      if (direct && !(path.endsWith("privacy.ts") && direct === "set_content_hidden")) {
        commands.add(direct);
      }
      if (ts.isIdentifier(node)) {
        let symbol = checker.getSymbolAtLocation(node);
        if (symbol && symbol.flags & ts.SymbolFlags.Alias) symbol = checker.getAliasedSymbol(symbol);
        const dependency = symbol?.valueDeclaration;
        if (dependency) read(dependency);
      }
    });
  }
  const source = program.getSourceFile(join(sourceRoot, entry))!;
  const declaration = source.statements.find(
    node => ts.isFunctionDeclaration(node) && node.name?.text === component,
  );
  expect(declaration).toBeDefined();
  read(declaration!);
  return commands;
}

test.each(overlays)("%s can invoke commands used by its UI", (label, entry, component) => {
  const permission = permissionFile
    .split("[[permission]]")
    .find(block => block.includes(`identifier = "allow-${label}-commands"`));
  expect(permission).toBeDefined();
  const allow = new Set([...permission!.matchAll(/^\s+"(\w+)",/gm)].map(match => match[1]));
  expect([...reachableCommands(entry, component)].filter(command => !allow.has(command)).sort()).toEqual([]);
  expect(allow.has("set_content_hidden")).toBe(false);
}, 20_000);

test("both quick overlay surfaces use the same restricted capability", () => {
  const capability = JSON.parse(readFileSync(join(import.meta.dir, "../capabilities/quick-overlay.json"), "utf8"));
  expect(capability.windows).toEqual(["quick-overlay", "quick-overlay-work"]);
  expect(capability.permissions).toContain("allow-quick-overlay-commands");
});
