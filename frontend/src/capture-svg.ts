/**
 * What html2canvas reads of the page's SVGs while it clones the page.
 *
 * It clones the whole page to draw any part of it, and copies the computed
 * style of every SVG element it meets onto the clone, one property at a
 * time. The page's stylesheet brings the count past fifteen hundred, nearly
 * all of them custom properties, and the page holds hundreds of such
 * elements that are not in the picture: the icon sprite, every other
 * diagram. In WebKit that comes to about ten milliseconds an element, all
 * in one task, and the window is stuck for seconds.
 */

/**
 * Run `clone`, the synchronous part of an html2canvas call, with the SVGs
 * `isPictured` picks out carrying their style without the custom properties and
 * every other SVG carrying nothing. What a custom property is used for is in
 * the computed values already.
 *
 * The others are still cloned, with their classes and attributes, so the
 * page is laid out as it was. That is why they are not left out with
 * `ignoreElements`: the blocks around a missing diagram would move. And
 * html2canvas has no option for what it copies, which leaves the function it
 * reads the styles with; it is put back before anything else can run.
 */
export function cloneWithPaintedSvgs<T>(
  isPictured: (svg: SVGElement) => boolean,
  clone: () => T,
): T {
  const read = window.getComputedStyle;
  const pictured = new Map<SVGElement, boolean>();
  let standard: string[] | undefined;

  window.getComputedStyle = (element, pseudoElement) => {
    const style = read.call(window, element, pseudoElement);
    if (pseudoElement || !(element instanceof SVGElement)) {
      return style;
    }
    const root = outermostSvg(element);
    let copied = pictured.get(root);
    if (copied === undefined) {
      copied = isPictured(root);
      pictured.set(root, copied);
    }
    if (!copied) {
      return listing(style, []);
    }
    standard ??= Array.from(style).filter((name) => !name.startsWith("--"));
    return listing(style, standard);
  };
  try {
    return clone();
  } finally {
    window.getComputedStyle = read;
  }
}

function outermostSvg(element: SVGElement): SVGElement {
  let root = element;
  while (root.ownerSVGElement) {
    root = root.ownerSVGElement;
  }
  return root;
}

/** `style`, enumerating only `names`. */
function listing(style: CSSStyleDeclaration, names: string[]): CSSStyleDeclaration {
  return new Proxy(style, {
    get(target, key) {
      if (key === "length") {
        return names.length;
      }
      if (key === "item") {
        return (index: number) => names[index] ?? "";
      }
      // The getters and methods of a style check what they are called on,
      // and refuse a proxy.
      const value = Reflect.get(target, key, target);
      return typeof value === "function" ? value.bind(target) : value;
    },
  });
}
