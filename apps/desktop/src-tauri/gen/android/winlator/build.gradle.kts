// Winlator 11.3 (https://github.com/brunodev85/winlator-app, LGPL-2.1), built into Plume as a
// library: Plume's built-in way of running Windows games on Android. See PLUME.md for what was
// changed from upstream and where its large runtime archives come from.

plugins {
    id("com.android.library")
}

android {
    namespace = "com.winlator"
    compileSdk = 37
    // The NDK upstream builds with: its C code relies on what NDK 24's clang allows.
    ndkVersion = "24.0.8215888"

    defaultConfig {
        minSdk = 26
        consumerProguardFiles("consumer-rules.pro")
        ndk {
            abiFilters += listOf("arm64-v8a")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }

    externalNativeBuild {
        cmake {
            path = file("src/main/cpp/CMakeLists.txt")
            version = "3.22.1"
        }
    }

    lint {
        abortOnError = false
        checkReleaseBuilds = false
    }
}

dependencies {
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.preference:preference:1.2.1")
    implementation("com.google.android.material:material:1.12.0")
    implementation("com.github.luben:zstd-jni:1.5.6-10@aar")
    implementation("org.tukaani:xz:1.12")
    implementation("org.apache.commons:commons-compress:1.28.0")
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
}
