import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import ts from "typescript";

function collectSourceFiles(dir: string): string[] {
  const results: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      results.push(...collectSourceFiles(full));
    } else if (/\.(tsx|ts)$/.test(entry.name)) {
      results.push(full);
    }
  }
  return results.sort();
}

function findHookViolations(filePath: string, rootDir: string): string[] {
  const sourceText = readFileSync(filePath, "utf8");
  const sf = ts.createSourceFile(filePath, sourceText, ts.ScriptTarget.Latest, true);
  const relPath = relative(rootDir, filePath).replaceAll("\\", "/");
  const violations: string[] = [];

  function hasTopLevelReturn(node: ts.Node): boolean {
    if (ts.isFunctionLike(node)) return false;
    if (ts.isReturnStatement(node)) return true;
    return ts.forEachChild(node, hasTopLevelReturn) ?? false;
  }

  function scanFunctionBody(body: ts.Block) {
    let seenReturn = false;

    for (const stmt of body.statements) {
      const scanNode = (node: ts.Node, branchDepth: number) => {
        if (ts.isFunctionLike(node)) return;

        if (ts.isCallExpression(node)) {
          let hookName: string | null = null;
          if (ts.isIdentifier(node.expression)) {
            hookName = node.expression.text;
          } else if (
            ts.isPropertyAccessExpression(node.expression) &&
            ts.isIdentifier(node.expression.expression) &&
            node.expression.expression.text === "React"
          ) {
            hookName = node.expression.name.text;
          }

          if (hookName && /^use[A-Z]/.test(hookName) && (seenReturn || branchDepth > 0)) {
            const { line, character } = sf.getLineAndCharacterOfPosition(node.getStart(sf));
            const reason = [
              seenReturn ? "after an early return" : null,
              branchDepth > 0 ? "inside a conditional/loop branch" : null,
            ]
              .filter(Boolean)
              .join(" and ");
            violations.push(`${relPath}:${line + 1}:${character + 1} calls ${hookName}() ${reason}`);
          }
        }

        const isBranching =
          ts.isIfStatement(node) ||
          ts.isConditionalExpression(node) ||
          ts.isForStatement(node) ||
          ts.isForOfStatement(node) ||
          ts.isForInStatement(node) ||
          ts.isWhileStatement(node) ||
          ts.isDoStatement(node) ||
          ts.isSwitchStatement(node) ||
          (ts.isBinaryExpression(node) &&
            (node.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken ||
              node.operatorToken.kind === ts.SyntaxKind.BarBarToken ||
              node.operatorToken.kind === ts.SyntaxKind.QuestionQuestionToken));

        if (isBranching) {
          ts.forEachChild(node, (child) => {
            if (ts.isIfStatement(node) && child === node.expression) {
              scanNode(child, branchDepth);
            } else if (ts.isConditionalExpression(node) && child === node.condition) {
              scanNode(child, branchDepth);
            } else if (ts.isBinaryExpression(node) && child === node.left) {
              scanNode(child, branchDepth);
            } else {
              scanNode(child, branchDepth + 1);
            }
          });
          return;
        }

        ts.forEachChild(node, (child) => scanNode(child, branchDepth));
      };

      scanNode(stmt, 0);
      if (hasTopLevelReturn(stmt)) {
        seenReturn = true;
      }
    }
  }

  function visit(node: ts.Node) {
    if (ts.isFunctionLike(node) && node.body && ts.isBlock(node.body)) {
      scanFunctionBody(node.body);
    }
    ts.forEachChild(node, visit);
  }

  visit(sf);
  return violations;
}

describe("React Rules of Hooks guard (prevents React error #310)", () => {
  test("no component or hook calls a React hook conditionally or after an early return", () => {
    const srcRoot = resolve(import.meta.dir, "../src");
    const files = collectSourceFiles(srcRoot);
    expect(files.length).toBeGreaterThan(0);

    const violations = files.flatMap((file) => findHookViolations(file, srcRoot));
    expect(violations).toEqual([]);
  });
});
