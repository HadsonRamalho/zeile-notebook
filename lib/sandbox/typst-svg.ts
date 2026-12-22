import createPurifier, { type Config, type DOMPurify } from "dompurify";

// What the Typst renderer writes for the page to show. Its script is left out.
const TAGS = [
  "svg",
  "style",
  "defs",
  "symbol",
  "g",
  "path",
  "rect",
  "use",
  "a",
  "image",
  "clipPath",
  "pattern",
  "linearGradient",
  "radialGradient",
  "stop",
  // Transparent text over the drawing, for selection.
  "foreignObject",
  "h5:div",
  "h5:span",
];

const ATTRIBUTES = [
  "class",
  "id",
  "style",
  "type",
  "target",
  "xmlns",
  "xmlns:xlink",
  "xmlns:h5",
  "viewBox",
  "preserveAspectRatio",
  "overflow",
  "x",
  "y",
  "width",
  "height",
  "d",
  "transform",
  "clip-path",
  "clip-rule",
  "clipPathUnits",
  "fill",
  "fill-opacity",
  "fill-rule",
  "opacity",
  "stroke",
  "stroke-dasharray",
  "stroke-dashoffset",
  "stroke-linecap",
  "stroke-linejoin",
  "stroke-miterlimit",
  "stroke-opacity",
  "stroke-width",
  "shape-rendering",
  "image-rendering",
  "patternUnits",
  "patternTransform",
  "gradientUnits",
  "gradientTransform",
  "spreadMethod",
  "x1",
  "y1",
  "x2",
  "y2",
  "cx",
  "cy",
  "r",
  "fx",
  "fy",
  "fr",
  "offset",
  "stop-color",
  "stop-opacity",
];

const LINK_ATTRIBUTES = ["href", "xlink:href"];

const CONFIG = {
  ALLOWED_TAGS: TAGS,
  ALLOWED_ATTR: [...ATTRIBUTES, ...LINK_ATTRIBUTES],
  ADD_URI_SAFE_ATTR: ATTRIBUTES,
  ALLOWED_URI_REGEXP: /^(?:https?:|mailto:|#)/i,
  HTML_INTEGRATION_POINTS: { foreignobject: true },
  RETURN_DOM_FRAGMENT: true,
} satisfies Config;

let purifier: DOMPurify | undefined;

function getPurifier(): DOMPurify {
  if (purifier) return purifier;
  purifier = createPurifier(window);
  // Only links lead outside: a drawing uses its own parts and embedded images.
  purifier.addHook("uponSanitizeAttribute", (element, attribute) => {
    if (!LINK_ATTRIBUTES.includes(attribute.attrName)) return;
    if (element.nodeName.toLowerCase() === "a") return;
    attribute.keepAttr = /^(?:#|data:image\/)/i.test(attribute.attrValue);
  });
  return purifier;
}

/**
 * Turns the SVG written by Typst into nodes that are safe to put in the page.
 * The document decides what its links and images are.
 */
export function sanitizeTypstSvg(svg: string): DocumentFragment {
  return getPurifier().sanitize(svg, CONFIG);
}

function sanitizedRoot(svg: string): SVGSVGElement | null {
  return sanitizeTypstSvg(svg).querySelector("svg");
}

/**
 * The drawing of a document that is being edited. Each page is sanitized on its
 * own and kept while it does not change, because sanitizing and laying out a
 * long document again on every pause would take longer than compiling it.
 */
export class TypstDrawing {
  private head = "";
  private root: SVGSVGElement | null = null;
  private pages: { svg: string; element: Element }[] = [];

  constructor(private readonly container: HTMLElement) {}

  update(svg: string) {
    const [head = "", ...pages] = svg.split(/(?=<g class="typst-page")/);
    this.updateHead(head);
    if (!this.root) return;

    const previous = this.pages;
    this.pages = [];
    for (const [index, page] of pages.entries()) {
      const old = previous[index];
      if (old?.svg === page) {
        this.pages.push(old);
        continue;
      }
      const element = sanitizedRoot(`<svg>${page}</svg>`)?.firstElementChild;
      if (!element) continue;
      if (old) old.element.replaceWith(element);
      else this.root.append(element);
      this.pages.push({ svg: page, element });
    }
    for (const { element } of previous.slice(pages.length)) element.remove();
  }

  /** The size of the drawing, its styles and the glyphs the pages refer to. */
  private updateHead(head: string) {
    if (head === this.head) return;
    const next = sanitizedRoot(head);
    if (!next) return;

    if (this.root) {
      next.append(...this.pages.map(({ element }) => element));
    }
    this.container.replaceChildren(next);
    this.root = next;
    this.head = head;
  }
}

const PIXELS_PER_POINT = 3;

/** Draws the first page as a PNG file. */
export async function typstPageToPng(svg: string): Promise<Blob | null> {
  const drawing = sanitizedRoot(svg);
  const page = drawing?.querySelector<SVGGElement>(".typst-page");
  if (!drawing || !page) return null;

  const width = Math.ceil(Number(page.dataset.pageWidth));
  const height = Math.ceil(Number(page.dataset.pageHeight));
  const canvas = document.createElement("canvas");
  canvas.width = width * PIXELS_PER_POINT;
  canvas.height = height * PIXELS_PER_POINT;
  const context = canvas.getContext("2d");
  if (!context) return null;

  // Invisible in the image, and some browsers refuse to export it.
  for (const text of drawing.querySelectorAll("foreignObject")) text.remove();
  drawing.removeAttribute("style");
  drawing.setAttribute("viewBox", `0 0 ${width} ${height}`);
  drawing.setAttribute("width", String(canvas.width));
  drawing.setAttribute("height", String(canvas.height));

  const url = URL.createObjectURL(
    new Blob([new XMLSerializer().serializeToString(drawing)], {
      type: "image/svg+xml",
    }),
  );
  try {
    const image = new Image();
    image.src = url;
    await image.decode();
    context.fillStyle = "#ffffff";
    context.fillRect(0, 0, canvas.width, canvas.height);
    context.drawImage(image, 0, 0);
  } finally {
    URL.revokeObjectURL(url);
  }
  return new Promise((resolve) => canvas.toBlob(resolve, "image/png"));
}
