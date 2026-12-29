interface Env {
  ASSETS: { fetch(request: Request | string): Promise<Response> };
  PUBLIC_ORIGIN: string;
}

const RELEASE = {
  version: "2.2.0",
  version_code: 220,
  published_at: "2026-12-29T15:36:00Z",
  release_url: "https://github.com/notsegun/wet/releases/tag/v2.2.0",
  notes: "in-app update system on fedora and android with automatic checks, sha-256 verification, one-click install, and seamless restart.",
  assets: {
    android: {
      version_code: 220,
      filename: "wet-2.2.0.apk",
      path: "/releases/wet-2.2.0.apk",
      url: "https://wet.ntsn.run/download/android?v=2.2.0",
      size: 11932145,
      sha256: "0cdef5d60bfff8910139cf3c70c3c9397d303a102bae5f1f37ab1528fdb90b14",
      content_type: "application/vnd.android.package-archive",
    },
    linux: {
      filename: "wet-2.2.0-linux-x86_64.tar.gz",
      path: "/releases/wet-2.2.0-linux-x86_64.tar.gz",
      url: "https://wet.ntsn.run/download/linux?v=2.2.0",
      install_script: "https://wet.ntsn.run/install.sh",
      size: 5320255,
      sha256: "eca71c161050d3dd94dd1026534c7aa5e67fe17ecc174996b4b2039316329796",
      content_type: "application/gzip",
    },
  },
} as const;

const NO_CACHE_HEADERS: Record<string, string> = {
  "Cache-Control": "no-store, no-cache, must-revalidate",
};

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

function androidManifest() {
  return {
    version: RELEASE.version,
    version_code: RELEASE.assets.android.version_code,
    filename: RELEASE.assets.android.filename,
    apk_url: RELEASE.assets.android.url,
    sha256: RELEASE.assets.android.sha256,
    size_bytes: RELEASE.assets.android.size,
    published_at: RELEASE.published_at,
    release_notes: RELEASE.notes,
    release_url: RELEASE.release_url,
  };
}

function linuxManifest() {
  return {
    version: RELEASE.version,
    filename: RELEASE.assets.linux.filename,
    download_url: RELEASE.assets.linux.url,
    install_script: RELEASE.assets.linux.install_script,
    sha256: RELEASE.assets.linux.sha256,
    size_bytes: RELEASE.assets.linux.size,
    published_at: RELEASE.published_at,
    release_notes: RELEASE.notes,
    release_url: RELEASE.release_url,
  };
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
    return json({ error: "release artifact unavailable" }, 404, NO_CACHE_HEADERS);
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
      return json(
        {
          ok: true,
          service: "wet",
          version: RELEASE.version,
          now: new Date().toISOString(),
        },
        200,
        NO_CACHE_HEADERS,
      );
    }

    if (path === "/api/releases/latest" || path === "/api/releases") {
      if (request.method !== "GET" && request.method !== "HEAD") {
        return json({ error: "method not allowed" }, 405, NO_CACHE_HEADERS);
      }
      return request.method === "HEAD"
        ? new Response(null, {
            status: 200,
            headers: { "Content-Type": "application/json", ...NO_CACHE_HEADERS, ...SECURITY_HEADERS },
          })
        : json(RELEASE, 200, NO_CACHE_HEADERS);
    }

    if (path === "/releases/android/latest.json") {
      if (request.method !== "GET" && request.method !== "HEAD") {
        return json({ error: "method not allowed" }, 405, NO_CACHE_HEADERS);
      }
      return request.method === "HEAD"
        ? new Response(null, {
            status: 200,
            headers: { "Content-Type": "application/json", ...NO_CACHE_HEADERS, ...SECURITY_HEADERS },
          })
        : json(androidManifest(), 200, NO_CACHE_HEADERS);
    }

    if (path === "/releases/linux/latest.json") {
      if (request.method !== "GET" && request.method !== "HEAD") {
        return json({ error: "method not allowed" }, 405, NO_CACHE_HEADERS);
      }
      return request.method === "HEAD"
        ? new Response(null, {
            status: 200,
            headers: { "Content-Type": "application/json", ...NO_CACHE_HEADERS, ...SECURITY_HEADERS },
          })
        : json(linuxManifest(), 200, NO_CACHE_HEADERS);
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
