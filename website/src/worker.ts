interface Env {
  ASSETS: { fetch(request: Request | string): Promise<Response> };
  PUBLIC_ORIGIN: string;
}

const RELEASE = {
  version: "2.1.0",
  published_at: "2026-12-29T08:31:00Z",
  notes: "wet stream v3 pipelined multi-stream tls 1.3 data plane, android zero-copy sending, and post-transfer speed telemetry.",
  assets: {
    android: {
      filename: "wet-2.1.0.apk",
      path: "/releases/wet-2.1.0.apk",
      url: "https://wet.ntsn.run/download/android",
      size: 11899377,
      sha256: "94cbd2ded61a7ed3d554971af68283fa33b33973917d66f82a07428e69caf8c9",
      content_type: "application/vnd.android.package-archive",
    },
    linux: {
      filename: "wet-2.1.0-linux-x86_64.tar.gz",
      path: "/releases/wet-2.1.0-linux-x86_64.tar.gz",
      url: "https://wet.ntsn.run/download/linux",
      install_script: "https://wet.ntsn.run/install.sh",
      size: 4154244,
      sha256: "094428b77edd9aed5ffdad821ad99b13fa4f6988ee0e492968c1f02b98327c06",
      content_type: "application/gzip",
    },
  },
} as const;

const SECURITY_HEADERS: Record<string, string> = {
  "Strict-Transport-Security": "max-age=63072000; includeSubDomains; preload",
  "X-Content-Type-Options": "nosniff",
  "Referrer-Policy": "strict-origin-when-cross-origin",
  "Permissions-Policy": "camera=(), microphone=(), geolocation=()",
  "Content-Security-Policy":
    "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'",
};

function json(data: unknown, status = 200, extra: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(data, null, 2), {
    status,
    headers: {
      "Content-Type": "application/json; charset=utf-8",
      "Cache-Control": "public, max-age=60",
      ...SECURITY_HEADERS,
      ...extra,
    },
  });
}

async function serveDownload(
  env: Env,
  request: Request,
  target: "android" | "linux",
): Promise<Response> {
  const asset = RELEASE.assets[target];
  const url = new URL(request.url);
  const assetReq = new Request(new URL(asset.path, url.origin), {
    method: request.method,
    headers: request.headers,
  });
  const res = await env.ASSETS.fetch(assetReq);
  if (!res.ok && res.status !== 206) {
    return json({ error: "Release artifact unavailable" }, 404);
  }
  const headers = new Headers(res.headers);
  headers.set("Content-Type", asset.content_type);
  headers.set("Content-Disposition", `attachment; filename="${asset.filename}"`);
  headers.set("Cache-Control", "no-store, no-cache, must-revalidate");
  headers.set("X-Wet-Version", RELEASE.version);
  headers.set("X-Wet-SHA256", asset.sha256);
  for (const [k, v] of Object.entries(SECURITY_HEADERS)) headers.set(k, v);
  return new Response(request.method === "HEAD" ? null : res.body, {
    status: res.status,
    headers,
  });
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);
    const path = url.pathname;

    if (path === "/api/health") {
      return json({
        ok: true,
        service: "wet",
        version: RELEASE.version,
        now: new Date().toISOString(),
      });
    }

    if (path === "/api/releases/latest" || path === "/api/releases") {
      if (request.method !== "GET" && request.method !== "HEAD") {
        return json({ error: "Method not allowed" }, 405);
      }
      return request.method === "HEAD"
        ? new Response(null, { status: 200, headers: { "Content-Type": "application/json", ...SECURITY_HEADERS } })
        : json(RELEASE);
    }

    if (path === "/download/android" || path === "/download/apk") {
      return serveDownload(env, request, "android");
    }

    if (path === "/download/linux" || path === "/download/fedora") {
      return serveDownload(env, request, "linux");
    }

    if (path === "/install.sh") {
      const res = await env.ASSETS.fetch(new Request(new URL("/install.sh", url.origin), request));
      const headers = new Headers(res.headers);
      headers.set("Content-Type", "text/plain; charset=utf-8");
      headers.set("Cache-Control", "public, max-age=300");
      for (const [k, v] of Object.entries(SECURITY_HEADERS)) headers.set(k, v);
      return new Response(request.method === "HEAD" ? null : res.body, {
        status: res.status,
        headers,
      });
    }

    const res = await env.ASSETS.fetch(request);
    const headers = new Headers(res.headers);
    for (const [k, v] of Object.entries(SECURITY_HEADERS)) headers.set(k, v);
    return new Response(res.body, { status: res.status, headers });
  },
};
