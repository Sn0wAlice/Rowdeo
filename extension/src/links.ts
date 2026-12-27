// Where a value or a document may lead. Anyone may have written it. Nothing here needs an editor.

const SCHEMES = ["http:", "https:", "mailto:"];

/**
 * The address as a browser reads it: its escapes stay as they are, and a host that imitates another
 * one with foreign letters shows. Undefined for anything that is not a page or a mail.
 */
export function linkTo(text: string): string | undefined {
  const url = URL.canParse(text) ? new URL(text) : undefined;
  return url && SCHEMES.includes(url.protocol) ? url.href : undefined;
}
