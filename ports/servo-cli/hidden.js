// Text that the page has but does not show, which `innerText` leaves out: elements
// with `display: none` (closed tabs, menus, dialogs), the `hidden` attribute, and
// `visibility: hidden`. Each hidden part is listed once, at its outermost hidden
// element, with a short description of that element. Script and style source and
// form values are not text and are left out.
(function () {
  var SKIP = { SCRIPT: 1, STYLE: 1, NOSCRIPT: 1, TEMPLATE: 1 };
  var BLOCK = /^(ADDRESS|ARTICLE|ASIDE|BLOCKQUOTE|BR|DD|DIALOG|DIV|DL|DT|FIELDSET|FIGCAPTION|FIGURE|FOOTER|FORM|H[1-6]|HEADER|HR|LI|MAIN|NAV|OL|P|PRE|SECTION|TABLE|TBODY|THEAD|TFOOT|TR|UL|SUMMARY|DETAILS|OPTION)$/;

  // An element is hidden when it is not rendered (`display: none`, which the
  // `hidden` attribute also gives) or rendered invisible (`visibility: hidden`).
  // Everything inside it is hidden too, so the search stops there.
  function hiddenRoot(el) {
    var style = getComputedStyle(el);
    return style.display === 'none' || style.visibility === 'hidden' ||
      style.visibility === 'collapse';
  }

  function describe(el) {
    var d = el.tagName.toLowerCase();
    if (el.id) d += '#' + el.id;
    var classes = (el.getAttribute('class') || '').trim().split(/\s+/).filter(Boolean).slice(0, 3);
    if (classes.length) d += '.' + classes.join('.');
    ['role', 'aria-label', 'aria-labelledby'].forEach(function (name) {
      var v = el.getAttribute(name);
      if (v) d += ' [' + name + '="' + v.slice(0, 60) + '"]';
    });
    return d;
  }

  function textOf(node, out) {
    for (var child = node.firstChild; child; child = child.nextSibling) {
      if (child.nodeType === 3) {
        out.push(child.data.replace(/\s+/g, ' '));
      } else if (child.nodeType === 1 && !SKIP[child.tagName]) {
        var block = BLOCK.test(child.tagName);
        if (block) out.push('\n');
        textOf(child, out);
        if (block) out.push('\n');
      }
    }
    return out;
  }
  function clean(parts) {
    return parts.join('').split('\n').map(function (l) { return l.trim(); })
      .filter(Boolean).join('\n');
  }

  var parts = [];
  function collect(node) {
    for (var child = node.firstElementChild; child; child = child.nextElementSibling) {
      if (SKIP[child.tagName]) continue;
      if (hiddenRoot(child)) {
        var text = clean(textOf(child, []));
        if (text) parts.push({ where: describe(child), text: text });
      } else {
        collect(child);
      }
    }
  }

  if (!document.body) return '';
  collect(document.body);
  return parts.map(function (p, i) {
    return '[' + (i + 1) + '] ' + p.where + '\n' + p.text;
  }).join('\n\n');
})()
