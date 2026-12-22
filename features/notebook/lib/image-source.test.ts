import { describe, expect, it } from "vitest";
import { externalImageHost } from "./image-source";

const PAGE = "https://zeile.test";

describe("externalImageHost", () => {
  it.each([
    "/logo.png",
    "logo.png",
    "../a/b.png?x=1",
    "https://zeile.test/logo.png",
    "data:image/png;base64,AAAA",
    "blob:https://zeile.test/1234",
    "",
  ])("treats %j as part of the page", (src) => {
    expect(externalImageHost(src, PAGE)).toBeNull();
  });

  it.each([
    ["https://img.example.com/a.png", "img.example.com"],
    ["//img.example.com/a.png", "img.example.com"],
    ["/\\img.example.com/a.png", "img.example.com"],
    ["  HTTPS://img.example.com/a.png", "img.example.com"],
    ["https://zeile.test@img.example.com/a.png", "img.example.com"],
    ["https://zeile.test.example.com/a.png", "zeile.test.example.com"],
    ["https://img.example.com:8443/a.png", "img.example.com:8443"],
    ["http://zeile.test/a.png", "zeile.test"],
  ])("names the host of %j", (src, host) => {
    expect(externalImageHost(src, PAGE)).toBe(host);
  });

  it("only trusts relative addresses while the page origin is unknown", () => {
    expect(externalImageHost("/logo.png", null)).toBeNull();
    expect(externalImageHost("data:image/png;base64,AAAA", null)).toBeNull();
    expect(externalImageHost("https://zeile.test/a.png", null)).toBe(
      "zeile.test",
    );
    expect(externalImageHost("https:a.png", null)).toBe("a.png");
    expect(externalImageHost("//img.example.com/a.png", null)).toBe(
      "img.example.com",
    );
  });
});
