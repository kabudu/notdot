const feed = "/windows/beta/latest.json";
const installer = /^\/windows\/beta\/releases\/((?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)-beta\.[1-9][0-9]*)\/notdot_\1_windows-x86_64-setup\.exe$/;
const accessCode = /^[A-Za-z0-9_-]+:[A-Za-z0-9_-]{32,}$/;
const sha256 = /^[0-9a-f]{64}$/;
const encoder = new TextEncoder();

function headers() {
  return new Headers({
    "Cache-Control": "private, no-store",
    "X-Content-Type-Options": "nosniff",
  });
}

async function enrolled(authorization, testers) {
  const token = /^Basic ([A-Za-z0-9+/]+={0,2})$/i.exec(authorization ?? "")?.[1];
  if (!token || token.length > 216 || !testers) return false;

  let code;
  let entries;
  try {
    code = atob(token);
    entries = JSON.parse(testers);
  } catch {
    return false;
  }
  if (code.length > 160 || !accessCode.test(code) || !entries || Array.isArray(entries)) {
    return false;
  }

  const name = code.slice(0, code.indexOf(":"));
  const hash = Object.hasOwn(entries, name) ? entries[name] : null;
  if (typeof hash !== "string" || !sha256.test(hash)) return false;

  const expected = Uint8Array.from(hash.match(/.{2}/g), value => parseInt(value, 16));
  const actual = await crypto.subtle.digest("SHA-256", encoder.encode(code));
  return crypto.subtle.timingSafeEqual(expected, actual);
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const path = url.pathname;
    const responseHeaders = headers();
    if (url.protocol !== "https:" || url.search || (path !== feed && !installer.test(path))) {
      return new Response(null, { status: 404, headers: responseHeaders });
    }
    if (request.method !== "GET" && request.method !== "HEAD") {
      responseHeaders.set("Allow", "GET, HEAD");
      return new Response(null, { status: 405, headers: responseHeaders });
    }
    if (!(await enrolled(request.headers.get("Authorization"), env.NOTDOT_BETA_TESTERS))) {
      responseHeaders.set("WWW-Authenticate", 'Basic realm="notdot beta"');
      return new Response(null, { status: 401, headers: responseHeaders });
    }

    const key = path.slice(1);
    const object = request.method === "HEAD"
      ? await env.BETA_RELEASES.head(key)
      : await env.BETA_RELEASES.get(key);
    if (!object) return new Response(null, { status: 404, headers: responseHeaders });

    responseHeaders.set("Content-Type", path === feed ? "application/json" : "application/octet-stream");
    responseHeaders.set("Content-Length", String(object.size));
    return new Response("body" in object ? object.body : null, { headers: responseHeaders });
  },
};
