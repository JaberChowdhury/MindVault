plugins {
    id("com.android.application")
}

android {
    namespace = "app.mindvault.mobile"
    compileSdk = 34

    defaultConfig {
        applicationId = "app.mindvault.mobile"
        minSdk = 26 // Vulkan 1.0 is mandatory from API 26+ (gpui-mobile)
        targetSdk = 34
        versionCode = 8
        versionName = "0.0.8"
        ndk {
            // arm64 for real phones, x86_64 for the emulator.
            abiFilters += listOf("arm64-v8a", "x86_64")
        }
        manifestPlaceholders["nativeLibraryName"] = "mindvault_mobile"
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
        debug {
            isDebuggable = true
            isJniDebuggable = true
        }
    }

    // Native lib is built by cargo-ndk into src/main/jniLibs, not CMake.
    externalNativeBuild {
        // Intentionally left empty.
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("src/main/jniLibs")
        }
    }

    packaging {
        jniLibs {
            // cargo-ndk copies every cdylib in the graph; gpui-mobile's
            // own .so is statically linked into libmindvault_mobile.so
            // and must not ship twice (it added ~370MB unstripped).
            // No keepDebugSymbols: AGP strips the debug .so, otherwise
            // the debug APK is ~830MB and barely installable.
            excludes += listOf("**/libgpui_mobile.so")
        }
    }

    lint {
        abortOnError = false
        checkReleaseBuilds = false
    }
}

// No AndroidX dependencies: the host activity is gpui-mobile's
// GpuiInputActivity (vendored under src/main/java/dev/gpui/mobile), which
// only needs the Android framework. Packages needing Java helpers
// (clipboard, camera, ...) are not enabled in mobile/Cargo.toml.
dependencies {
}
