import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { XfadeMark } from "./Icons";

const desktopIcon = new URL("../../src-tauri/icons/128x128.png", import.meta.url).href;

describe("XfadeMark", () => {
  it("uses the desktop brand asset at the requested size", () => {
    const container = document.createElement("div");
    container.innerHTML = renderToStaticMarkup(<XfadeMark size={24} className="brand" />);
    const image = container.querySelector("img");

    expect(image?.getAttribute("src")).toBe(desktopIcon);
    expect(image?.getAttribute("width")).toBe("24");
    expect(image?.getAttribute("height")).toBe("24");
    expect(image?.getAttribute("alt")).toBe("");
    expect(image?.className).toBe("brand");
  });
});
