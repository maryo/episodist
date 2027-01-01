import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "com.episodist"
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }
    defaultConfig {
        applicationId = "com.episodist"
        minSdk = 26
        targetSdk = 37
        versionCode = 1
        versionName = "0.1.0"
    }
    // Episodist's own key (build/build.sh keeps it in a Docker volume,
    // /root/.android/release.properties): debug builds signed alike, each
    // installed over the other
    val key = Properties().apply {
        val f = file("/root/.android/release.properties")
        if (f.exists()) f.inputStream().use { load(it) }
    }
    signingConfigs {
        if (key.isNotEmpty()) create("episodist") {
            storeFile = file(key.getProperty("storeFile"))
            storePassword = key.getProperty("password")
            keyAlias = key.getProperty("alias")
            keyPassword = key.getProperty("password")
        }
    }
    buildTypes {
        val signing = signingConfigs.findByName("episodist")
        getByName("release") {
            signingConfig = signing
            // (the icons' set is big: only those used kept)
            isMinifyEnabled = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
        }
        getByName("debug") { if (signing != null) signingConfig = signing }
    }
    buildFeatures { compose = true }
}

dependencies {
    val compose = platform("androidx.compose:compose-bom:2026.12.00")
    implementation(compose)
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-extended")
    implementation("androidx.activity:activity-compose:1.13.1")
    implementation("androidx.core:core-ktx:1.20.0")
    // (the library's new episodes asked of the PC once a day, see News.kt)
    implementation("androidx.work:work-runtime-ktx:2.10.1")
    // the QR code scanned by Google's scanner (its own camera screen: no camera permission)
    implementation("com.google.android.gms:play-services-code-scanner:16.1.0")
}
