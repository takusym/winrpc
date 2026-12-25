/**
 * Versions between a winrpc server and its clients (rustify's docs/updates.md, "Peer levels": P1, and P2 in
 * the tray). The Rust side of the client is rs/src/peer.rs, held to the same texts by the parity cases.
 *
 * - Every answer of the server to a request that passed the token check carries `X-Winrpc-Version` (its
 *   winrpc version) and `X-Winrpc-Protocol` (PROTOCOL); GET /health and GET /version say both to such a
 *   request too. Anyone without the token, a 401 included, gets neither: the version would help them
 *   fingerprint a vulnerable build.
 * - Every request of a client (the CLI, the tray) carries the same two headers for itself. The server
 *   answers it as before, whatever they say.
 * - A client that gets an answer from a server older than itself, or on another protocol, says once on
 *   stderr which side to update and how. A server that says neither (winrpc 0.1.0, or not winrpc at all)
 *   is taken as it is, without a word.
 *
 * A copy run from a checkout gives its package.json version with `+checkout` added: that version is not
 * raised between releases (the release workflow stamps the version it publishes), so a checkout's version
 * is shown as it is but never called older.
 */
import { compareVersions, installedCopy, packageRoot, versionAt } from "../updates.mjs";

/** Raised whenever what goes between server and client changes incompatibly. */
export const PROTOCOL = 1;
export const VERSION_HEADER = "x-winrpc-version";
export const PROTOCOL_HEADER = "x-winrpc-protocol";

const CHECKOUT = "+checkout";
/** A version as a peer may give it: in a header, in a terminal. */
const PLAIN = /^[0-9A-Za-z.+-]{1,64}$/;

/** `version` when it is plain enough to send and to show, else null. */
export function plainVersion(version: unknown): string | null {
  return typeof version === "string" && PLAIN.test(version) ? version : null;
}

/** This copy's version as it gives it to a peer, or null when its package.json gives none. */
export function ownVersion(from: string | URL = import.meta.url): string | null {
  const root = packageRoot(from, "winrpc");
  const version = plainVersion(root ? versionAt(root) : null);
  if (!version) return null;
  return installedCopy(root) ? version : `${version}${CHECKOUT}`;
}

const fromCheckout = (version: string | null) => !!version && version.endsWith(CHECKOUT);

/** Whether `peer` is an older winrpc than `own`: never for a checkout's version or one that cannot be read. */
export function isOlder(peer: string | null, own: string | null): boolean {
  return !!peer && !!own && !fromCheckout(peer) && compareVersions(peer, own) < 0;
}

/** The headers a client sends for itself. */
export function clientHeaders(own: string | null): Record<string, string> {
  return { ...(own ? { [VERSION_HEADER]: own } : {}), [PROTOCOL_HEADER]: String(PROTOCOL) };
}

export interface Peer {
  version: string | null;
  protocol: number | null;
}

/** What an answer's headers say of the server; null for what they do not say plainly. */
export function peerOf(headers: Headers): Peer {
  const protocol = headers.get(PROTOCOL_HEADER) ?? "";
  return { version: plainVersion(headers.get(VERSION_HEADER)), protocol: /^\d{1,9}$/.test(protocol) ? Number(protocol) : null };
}

const speaks = (protocol: number, version: string | null) => `protocol ${protocol}${version ? ` (winrpc ${version})` : ""}`;

/**
 * What a client says of the server at `url` (its base URL, without the token) when the server is older than
 * the client (`own`) or speaks another protocol, or null.
 */
export function serverNotice(url: string, server: Peer, own: string | null): string | null {
  const { version, protocol } = server;
  if (protocol !== null && protocol !== PROTOCOL) {
    const both = `The winrpc server at ${url} speaks ${speaks(protocol, version)}; this client speaks ${speaks(PROTOCOL, own)}.`;
    if (protocol < PROTOCOL) {
      return `${both} Update the server: ${fromCheckout(version) ? "pull its checkout" : "`winrpc upgrade` on that machine"}, then restart \`winrpc serve\`.`;
    }
    return `${both} Update this client: ${fromCheckout(own) ? "pull this checkout" : "`winrpc upgrade` here"}.`;
  }
  if (isOlder(version, own)) {
    return `The winrpc server at ${url} runs winrpc ${version}, older than this client (${own}). Update the server: \`winrpc upgrade\` on that machine, then restart \`winrpc serve\`.`;
  }
  return null;
}
