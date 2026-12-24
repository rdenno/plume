import java.util.Properties
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("rust")
}

val tauriProperties = Properties().apply {
    val propFile = file("tauri.properties")
    if (propFile.exists()) {
        propFile.inputStream().use { load(it) }
    }
}

android {
    compileSdk = 37
    namespace = "dev.plume.launcher"
    defaultConfig {
        manifestPlaceholders["usesCleartextTraffic"] = "false"
        applicationId = "dev.plume.launcher"
        minSdk = 26
        // Winlator runs programs (Box64, Wine) that it unpacks into the app's own storage.
        // Android allows that only to apps that target API 28 or lower, as Winlator itself does.
        targetSdk = 28
        versionCode = tauriProperties.getProperty("tauri.android.versionCode", "1").toInt()
        versionName = tauriProperties.getProperty("tauri.android.versionName", "1.0")
    }
    // A release APK has to be signed to be installable. Without a key of your own it gets the
    // local debug key: fine for sideloading, but an update must be signed with the same key.
    val keystore = System.getenv("PLUME_KEYSTORE")?.takeIf { it.isNotEmpty() }
    val releaseSigning = if (keystore == null) {
        signingConfigs.getByName("debug")
    } else {
        signingConfigs.create("release") {
            storeFile = file(keystore)
            storePassword = System.getenv("PLUME_KEYSTORE_PASSWORD")
            keyAlias = System.getenv("PLUME_KEY_ALIAS")
            keyPassword = System.getenv("PLUME_KEY_PASSWORD")
        }
    }
    buildTypes {
        getByName("debug") {
            manifestPlaceholders["usesCleartextTraffic"] = "true"
            isDebuggable = true
            isJniDebuggable = true
            isMinifyEnabled = false
            packaging {
                jniLibs.keepDebugSymbols.add("*/arm64-v8a/*.so")
                jniLibs.keepDebugSymbols.add("*/armeabi-v7a/*.so")
                jniLibs.keepDebugSymbols.add("*/x86/*.so")
                jniLibs.keepDebugSymbols.add("*/x86_64/*.so")
            }
        }
        getByName("release") {
            signingConfig = releaseSigning
            optimization {
               enable = true
            }
            proguardFiles(
                *fileTree(".") {
                  include("**/*.pro")
                  exclude("build/**")
                }.files.toTypedArray()
            )
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }
    buildFeatures {
        buildConfig = true
    }
    lint {
        // Plume is installed from its releases, not Google Play, whose target-level rule is
        // what this check enforces. See targetSdk above for why it is 28.
        disable += "ExpiredTargetSdkVersion"
    }
    packaging {
        // Winlator starts some of its native libraries as programs (PulseAudio), so they must
        // be extracted to disk on install rather than read from inside the APK.
        jniLibs.useLegacyPackaging = true
    }
}

kotlin {
    compilerOptions {
        jvmTarget = JvmTarget.JVM_1_8
    }
}

rust {
    rootDirRel = "../../../"
}

dependencies {
    implementation(project(":winlator"))
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("com.google.android.material:material:1.12.0")
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.1.4")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.0")
}

apply(from = file("tauri.build.gradle.kts"))
