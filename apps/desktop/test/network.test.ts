// @vitest-environment jsdom
import { SuiteError } from "@suite-media/client";
import { describe, expect, it } from "vitest";
import { describeNetworkError } from "../src/components/NetworkCard";

describe("accès réseau", () => {
  it("explique les refus du moteur", () => {
    expect(describeNetworkError(new SuiteError("token_required", "x"))).toMatch(/jeton/);
    expect(describeNetworkError(new SuiteError("forbidden", "x"))).toMatch(/Seul le poste/);
    expect(describeNetworkError(new SuiteError("network_fixed", "x"))).toMatch(/permanent/);
    expect(describeNetworkError(new SuiteError("network_error", "port pris"))).toBe("port pris");
  });
});
