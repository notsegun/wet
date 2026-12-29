package run.ntsn.wet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import run.ntsn.wet.updates.AndroidReleaseManifest
import run.ntsn.wet.updates.InstalledAndroidVersion
import run.ntsn.wet.updates.VersionCheck

class VersionCheckTest {
    @Test
    fun comparesSemverProperly() {
        assertTrue(VersionCheck.compareVersions("2.2.0", "2.1.0") > 0)
        assertTrue(VersionCheck.compareVersions("2.10.0", "2.2.0") > 0)
        assertEquals(0, VersionCheck.compareVersions("v2.2.0", "2.2.0"))
        assertTrue(VersionCheck.compareVersions("2.1.9", "2.2.0") < 0)
    }

    @Test
    fun prefersVersionCodeWhenPresent() {
        val installed = InstalledAndroidVersion(version = "2.2.0", versionCode = 220)
        val sameVerHigherBuild = AndroidReleaseManifest(
            version = "2.2.0",
            versionCode = 221,
            filename = "wet-2.2.0.apk",
            apkUrl = "https://wet.ntsn.run/download/android",
            sha256 = "abc",
            sizeBytes = 1024,
            publishedAt = null,
            releaseNotes = null,
            releaseUrl = null,
        )
        assertTrue(VersionCheck.isNewerAndroidRelease(installed, sameVerHigherBuild))

        val olderBuild = sameVerHigherBuild.copy(version = "2.2.0", versionCode = 220)
        assertFalse(VersionCheck.isNewerAndroidRelease(installed, olderBuild))
    }

    @Test
    fun parsesDirectAndCombinedAndroidManifests() {
        val direct = """
            {
              "version": "2.3.0",
              "version_code": 230,
              "filename": "wet-2.3.0.apk",
              "apk_url": "https://wet.ntsn.run/download/android?v=2.3.0",
              "sha256": "deadbeef",
              "size_bytes": 12000000,
              "release_notes": "in-app updater",
              "release_url": "https://github.com/notsegun/wet/releases/tag/v2.3.0"
            }
        """.trimIndent()
        val parsedDirect = VersionCheck.parseManifestJson(direct)
        assertEquals("2.3.0", parsedDirect.version)
        assertEquals(230, parsedDirect.versionCode)
        assertEquals("deadbeef", parsedDirect.sha256)
        assertEquals(12000000L, parsedDirect.sizeBytes)

        val combined = """
            {
              "version": "2.4.0",
              "notes": "combined notes",
              "assets": {
                "android": {
                  "version_code": 240,
                  "filename": "wet-2.4.0.apk",
                  "url": "https://wet.ntsn.run/download/android",
                  "size": 11500000,
                  "sha256": "cafebabe"
                }
              }
            }
        """.trimIndent()
        val parsedCombined = VersionCheck.parseManifestJson(combined)
        assertEquals("2.4.0", parsedCombined.version)
        assertEquals(240, parsedCombined.versionCode)
        assertEquals("cafebabe", parsedCombined.sha256)
        assertEquals("combined notes", parsedCombined.releaseNotes)
    }
}
