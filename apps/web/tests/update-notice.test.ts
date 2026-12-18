import { expect, test } from "bun:test";
import { version } from "../package.json";
import { newerDeployment } from "../src/components/UpdateNotice";

test("web refresh only targets a newer deployment and respects per-release dismissal", () => {
  const [major, minor] = version.split(".").map(Number);
  const next = `${major}.${minor + 1}.0`;
  expect(newerDeployment("0.7.1", null)).toBe(false);
  expect(newerDeployment(version, null)).toBe(false);
  expect(newerDeployment(next, "0.7.1")).toBe(true);
  expect(newerDeployment(next, next)).toBe(false);
  expect(newerDeployment("invalid", null)).toBe(false);
});
