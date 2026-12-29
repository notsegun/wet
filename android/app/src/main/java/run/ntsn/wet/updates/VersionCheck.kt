package run.ntsn.wet.updates

import com.google.gson.JsonParser

data class InstalledAndroidVersion(
    val version: String,
    val versionCode: Int?,
)

data class AndroidReleaseManifest(
    val version: String,
    val versionCode: Int?,
    val filename: String,
    val apkUrl: String,
    val sha256: String?,
    val sizeBytes: Long,
    val publishedAt: String?,
    val releaseNotes: String?,
    val releaseUrl: String?,
)

object VersionCheck {
    private val semverRegex = Regex("^v?(\\d+)\\.(\\d+)\\.(\\d+)")

    fun parseSemver(value: String): Triple<Int, Int, Int>? {
        val m = semverRegex.find(value.trim()) ?: return null
        val major = m.groupValues[1].toIntOrNull() ?: return null
        val minor = m.groupValues[2].toIntOrNull() ?: return null
        val patch = m.groupValues[3].toIntOrNull() ?: return null
        return Triple(major, minor, patch)
    }

    fun compareVersions(a: String, b: String): Int {
        val pa = parseSemver(a)
        val pb = parseSemver(b)
        if (pa == null || pb == null) {
            return a.trim().compareTo(b.trim())
        }
        if (pa.first != pb.first) return pa.first.compareTo(pb.first)
        if (pa.second != pb.second) return pa.second.compareTo(pb.second)
        return pa.third.compareTo(pb.third)
    }

    fun isNewerAndroidRelease(
        current: InstalledAndroidVersion,
        manifest: AndroidReleaseManifest,
    ): Boolean {
        val currentCode = current.versionCode
        val manifestCode = manifest.versionCode
        if (currentCode != null && manifestCode != null && currentCode > 0 && manifestCode > 0) {
            if (manifestCode != currentCode) {
                return manifestCode > currentCode
            }
        }
        return compareVersions(manifest.version, current.version) > 0
    }

    fun parseManifestJson(raw: String): AndroidReleaseManifest {
        val root = JsonParser.parseString(raw).asJsonObject
        val version = root.get("version")?.takeIf { !it.isJsonNull }?.asString?.trim().orEmpty()
        require(version.isNotEmpty()) { "invalid release manifest" }

        // Direct per-platform manifest (/releases/android/latest.json)
        val directUrl = root.get("apk_url")?.takeIf { !it.isJsonNull }?.asString?.trim()
            ?: root.get("apkUrl")?.takeIf { !it.isJsonNull }?.asString?.trim()
        if (!directUrl.isNullOrEmpty()) {
            require(directUrl.startsWith("https://") || directUrl.startsWith("http://")) {
                "invalid apk download url"
            }
            val code = (root.get("version_code") ?: root.get("versionCode"))
                ?.takeIf { !it.isJsonNull }?.asInt
            val size = (root.get("size_bytes") ?: root.get("sizeBytes"))
                ?.takeIf { !it.isJsonNull }?.asLong ?: 0L
            val sha = root.get("sha256")?.takeIf { !it.isJsonNull }?.asString?.trim()
                ?.takeIf { it.isNotEmpty() }
            val filename = root.get("filename")?.takeIf { !it.isJsonNull }?.asString?.trim()
                ?.takeIf { it.isNotEmpty() } ?: "wet-$version.apk"
            val published = (root.get("published_at") ?: root.get("publishedAt"))
                ?.takeIf { !it.isJsonNull }?.asString?.trim()?.takeIf { it.isNotEmpty() }
            val notes = (root.get("release_notes") ?: root.get("releaseNotes") ?: root.get("notes"))
                ?.takeIf { !it.isJsonNull }?.asString?.trim()?.takeIf { it.isNotEmpty() }
            val relUrl = (root.get("release_url") ?: root.get("releaseUrl"))
                ?.takeIf { !it.isJsonNull }?.asString?.trim()?.takeIf { it.isNotEmpty() }
            return AndroidReleaseManifest(
                version = version,
                versionCode = code,
                filename = filename,
                apkUrl = directUrl,
                sha256 = sha,
                sizeBytes = size.coerceAtLeast(0L),
                publishedAt = published,
                releaseNotes = notes,
                releaseUrl = relUrl,
            )
        }

        // Combined manifest fallback (/api/releases/latest)
        val androidObj = root.getAsJsonObject("assets")?.getAsJsonObject("android")
            ?: throw IllegalArgumentException("android release missing from manifest")
        val url = androidObj.get("url")?.takeIf { !it.isJsonNull }?.asString?.trim().orEmpty()
        require(url.startsWith("https://") || url.startsWith("http://")) {
            "invalid apk download url"
        }
        val code = (androidObj.get("version_code") ?: root.get("version_code"))
            ?.takeIf { !it.isJsonNull }?.asInt
        val size = androidObj.get("size")?.takeIf { !it.isJsonNull }?.asLong ?: 0L
        val sha = androidObj.get("sha256")?.takeIf { !it.isJsonNull }?.asString?.trim()
            ?.takeIf { it.isNotEmpty() }
        val filename = androidObj.get("filename")?.takeIf { !it.isJsonNull }?.asString?.trim()
            ?.takeIf { it.isNotEmpty() } ?: "wet-$version.apk"
        val published = root.get("published_at")?.takeIf { !it.isJsonNull }?.asString?.trim()
            ?.takeIf { it.isNotEmpty() }
        val notes = root.get("notes")?.takeIf { !it.isJsonNull }?.asString?.trim()
            ?.takeIf { it.isNotEmpty() }
        val relUrl = root.get("release_url")?.takeIf { !it.isJsonNull }?.asString?.trim()
            ?.takeIf { it.isNotEmpty() }

        return AndroidReleaseManifest(
            version = version,
            versionCode = code,
            filename = filename,
            apkUrl = url,
            sha256 = sha,
            sizeBytes = size.coerceAtLeast(0L),
            publishedAt = published,
            releaseNotes = notes,
            releaseUrl = relUrl,
        )
    }
}
