// Root project: packages the cargo-ndk-built Rust cdylib into an APK.
// Build order (see mobile/README.md):
//   cargo ndk -t arm64-v8a -P 26 -o mobile/android/app/src/main/jniLibs build
//   cd mobile/android && ./gradlew assembleDebug
buildscript {
    repositories {
        google()
        mavenCentral()
    }
    dependencies {
        classpath("com.android.tools.build:gradle:9.1.0")
    }
}
tasks.register("clean", Delete::class) {
    delete(rootProject.layout.buildDirectory)
}
