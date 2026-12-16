/*
 * Sherex AMD: the launcher in Portuguese or English. The language follows the PC's (Windows
 * display language, as the webview reports it) unless one is picked in the rail; the pick is
 * kept in localStorage and applies after a reload.
 *
 * The launcher's text is written in either language in the code, so instead of a key for each
 * string, the text on the page is translated as it appears: every text node and its title,
 * aria-label and placeholder attributes are looked up in `i18n-pairs.json` ({en, pt} pairs)
 * and replaced by the other language's text when it is not the one shown. Text that varies
 * (counts, paths) is written with `t()` where it is made. `data-no-i18n` keeps a subtree as it
 * is (the console's lines, the language picker).
 */
import pairs from './i18n-pairs.json'
// Sherex AMD: English text with values in it (Rust messages, errors): [pattern, Portuguese].
import ptPatterns from './i18n-patterns.json'

export type Lang = 'pt' | 'en'
export type LangPref = 'auto' | Lang

const KEY = 'sherex.lang'

export function langPref(): LangPref {
  try {
    const value = localStorage.getItem(KEY)
    if (value === 'pt' || value === 'en') return value
  } catch {
    // No storage: the PC's language.
  }
  return 'auto'
}

/** The PC's language: Portuguese for any `pt-*`, English for everything else. */
export function systemLang(): Lang {
  const first = (navigator.languages?.[0] || navigator.language || 'en').toLowerCase()
  return first.startsWith('pt') ? 'pt' : 'en'
}

export const lang: Lang = (() => {
  const pref = langPref()
  return pref === 'auto' ? systemLang() : pref
})()

/** Keeps `pref` and reloads the launcher in that language. */
export function setLangPref(pref: LangPref): void {
  try {
    if (pref === 'auto') localStorage.removeItem(KEY)
    else localStorage.setItem(KEY, pref)
  } catch {
    // No storage: the pick lasts for this run only.
  }
  location.reload()
}

/** The text for the language shown: `en` or `pt`. */
export function t(en: string, pt: string): string {
  return lang === 'pt' ? pt : en
}

/** A number in the language shown (1,234 / 1.234). */
export function num(n: number, digits = 0): string {
  return n.toLocaleString(lang === 'pt' ? 'pt-BR' : 'en-US', {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  })
}

const norm = (text: string) => text.replace(/\s+/g, ' ').trim()

/** Source text (the other language's) to the text shown. */
const table = new Map<string, string>()
for (const pair of pairs as { en: string; pt: string }[]) {
  const [from, to] = lang === 'pt' ? [pair.en, pair.pt] : [pair.pt, pair.en]
  if (from && to && norm(from) !== norm(to)) table.set(norm(from), to)
}

/** Text that varies, by pattern: `[source pattern, replacement]` for the language shown. */
const patterns: [RegExp, string][] =
  lang === 'pt'
    ? [
        [/^([\d.,]+) lines captured$/, '$1 linhas registradas'],
        [/^([\d.,]+) \/ ([\d.,]+) verified · SHA-256$/, '$1 / $2 verificados · SHA-256'],
        [/^Translating shaders · ([\d.,]+) \/ ([\d.,]+)$/, 'Traduzindo shaders · $1 / $2'],
        [/^Sherex AMD v([\w.]+) · base VODKA ([\w.]+) · Quick settings save automatically and apply when the game starts\.$/,
          'Sherex AMD v$1 · base VODKA $2 · As configurações rápidas salvam sozinhas e valem quando o jogo abrir.'],
        ...(ptPatterns as [string, string][]).flatMap(([source, to]): [RegExp, string][] => {
          try {
            return [[new RegExp(source), to]]
          } catch {
            return []
          }
        }),
      ]
    : [
        [/^([\d.,]+) linhas registradas$/, '$1 lines captured'],
      ]

function translated(text: string): string | null {
  const key = norm(text)
  if (!key) return null
  let to = table.get(key)
  if (to === undefined) {
    for (const [pattern, replacement] of patterns) {
      if (pattern.test(key)) {
        to = key.replace(pattern, replacement)
        break
      }
    }
  }
  if (to === undefined || to === key) return null
  // Keeps the spaces around the text, which separate it from its neighbours.
  const lead = text.match(/^\s*/)?.[0] ?? ''
  const trail = text.match(/\s*$/)?.[0] ?? ''
  return lead + to + trail
}

/** Sherex AMD: `text` (a message from the Rust side) in the language shown, if the table or a pattern has it. */
export function tr(text: string): string {
  return translated(text) ?? text
}

const ATTRS = ['title', 'aria-label', 'placeholder', 'data-tip'] as const

function skipped(node: Node): boolean {
  const element = node instanceof Element ? node : node.parentElement
  if (!element) return true
  return !!element.closest('[data-no-i18n], script, style, textarea, #log-console')
}

function translateElement(element: Element): void {
  for (const name of ATTRS) {
    const value = element.getAttribute(name)
    if (value) {
      const to = translated(value)
      if (to !== null) element.setAttribute(name, to)
    }
  }
}

function translateTree(root: Node): void {
  if (skipped(root)) return
  if (root.nodeType === Node.TEXT_NODE) {
    const to = translated(root.nodeValue ?? '')
    if (to !== null) root.nodeValue = to
    return
  }
  if (!(root instanceof Element)) return
  translateElement(root)
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, {
    acceptNode: node =>
      node instanceof Element && node.matches('[data-no-i18n], script, style, textarea, #log-console')
        ? NodeFilter.FILTER_REJECT
        : NodeFilter.FILTER_ACCEPT,
  })
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if (node.nodeType === Node.TEXT_NODE) {
      const to = translated(node.nodeValue ?? '')
      if (to !== null) node.nodeValue = to
    } else {
      translateElement(node as Element)
    }
  }
}

/** Translates the page now and everything put on it later. */
export function startTranslating(): void {
  document.documentElement.lang = lang === 'pt' ? 'pt-BR' : 'en'
  translateTree(document.body)
  new MutationObserver(records => {
    for (const record of records) {
      if (record.type === 'childList') {
        record.addedNodes.forEach(translateTree)
      } else if (record.type === 'characterData') {
        if (!skipped(record.target)) translateTree(record.target)
      } else if (record.type === 'attributes' && record.target instanceof Element && !skipped(record.target)) {
        translateElement(record.target)
      }
    }
  }).observe(document.body, {
    childList: true,
    subtree: true,
    characterData: true,
    attributes: true,
    attributeFilter: [...ATTRS],
  })
}
