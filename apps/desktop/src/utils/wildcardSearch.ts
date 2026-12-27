function escapeRegExpChar(ch: string): string {
  return ch.replace(/[.+^${}()|[\]\\]/g, "\\$&");
}

/**
 * Normalizes a wildcard search token according to CanX R3.4 rules:
 * - Plain tokens without `*` or `?` become `*token*` (substring match).
 * - Tokens starting with `*` and not ending with `*` (e.g. `*aaaa`) have `*`
 *   appended (`*aaaa*`) so `*aaaa` behaves identically to `*aaaa*`.
 */
export function normalizeWildcardPattern(pattern: string): string {
  const trimmed = pattern.trim();
  if (!trimmed) return "";
  if (!trimmed.includes("*") && !trimmed.includes("?")) {
    return `*${trimmed}*`;
  }
  if (trimmed.startsWith("*") && !trimmed.endsWith("*")) {
    return `${trimmed}*`;
  }
  return trimmed;
}

const regexCache = new Map<string, RegExp>();

function getWildcardRegex(normalizedPattern: string): RegExp {
  const cached = regexCache.get(normalizedPattern);
  if (cached) return cached;

  let expr = "^";
  for (let i = 0; i < normalizedPattern.length; i++) {
    const ch = normalizedPattern[i];
    if (ch === "*") expr += "[\\s\\S]*";
    else if (ch === "?") expr += "[\\s\\S]";
    else expr += escapeRegExpChar(ch);
  }
  expr += "$";
  const re = new RegExp(expr, "i");
  if (regexCache.size > 512) {
    regexCache.clear();
  }
  regexCache.set(normalizedPattern, re);
  return re;
}

/**
 * Case-insensitive match of a single search token against `text`.
 * Supports `*` (0..N chars), `?` (1 char), plain substring tokens,
 * and leading-`*` expansion (`*aaaa` == `*aaaa*`).
 */
export function matchesWildcardToken(text: string, token: string): boolean {
  const raw = token.trim();
  if (!raw) return true;
  if (!raw.includes("*") && !raw.includes("?")) {
    return text.toLowerCase().includes(raw.toLowerCase());
  }
  const normalized = normalizeWildcardPattern(raw);
  return getWildcardRegex(normalized).test(text);
}

/**
 * Matches `text` against a whitespace-separated search query (AND across tokens).
 */
export function matchesWildcardQuery(text: string, query: string): boolean {
  const trimmed = query.trim();
  if (!trimmed) return true;
  const tokens = trimmed.split(/\s+/).filter(Boolean);
  return tokens.every((tok) => matchesWildcardToken(text, tok));
}

/**
 * Matches an array of searchable field strings against a whitespace-separated query.
 * Every token must match at least one non-empty target field (or the joined haystack
 * for plain substring tokens).
 */
export function matchesWildcardTargets(targets: string[], query: string): boolean {
  const trimmed = query.trim();
  if (!trimmed) return true;
  const tokens = trimmed.split(/\s+/).filter(Boolean);
  const nonEmpty = targets.filter((t) => t.length > 0);
  if (nonEmpty.length === 0) return false;
  const haystack = nonEmpty.join(" ").toLowerCase();

  for (const tok of tokens) {
    if (tok.includes("*") || tok.includes("?")) {
      if (!nonEmpty.some((t) => matchesWildcardToken(t, tok))) {
        return false;
      }
    } else if (!haystack.includes(tok.toLowerCase())) {
      return false;
    }
  }
  return true;
}
