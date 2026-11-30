plugins { alias(libs.plugins.android.application) }

android {
    namespace = "dev.pocketperiph"
    compileSdk = 35
    ndkVersion = "28.2.13676358"
    externalNativeBuild.cmake {
        path = file("src/main/cpp/CMakeLists.txt")
        version = "3.22.1"
    }
    defaultConfig {
        applicationId = "dev.pocketperiph"
        minSdk = 29
        targetSdk = 35
        versionCode = 1
        versionName = "0.1"
        ndk.abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86_64")
        externalNativeBuild.cmake.arguments += "-DANDROID_STL=c++_static"
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

val buildAec by tasks.registering(Exec::class) {
    commandLine(rootProject.file("../aec/build-android.sh"))
    environment("ANDROID_HOME", androidComponents.sdkComponents.sdkDirectory.get().asFile.absolutePath)
}
tasks.configureEach {
    if (name.startsWith("configureCMake") || name.startsWith("buildCMake")) {
        dependsOn(buildAec)
    }
}

val vectors = rootProject.file("../proto/vectors.json")
tasks.withType<Test>().configureEach {
    useTestNG()
    inputs.file(vectors)
    systemProperty("protocol.vectors", vectors.absolutePath)
}

dependencies {
    implementation(libs.coroutines.android)
    testImplementation(libs.gson)
    testImplementation(libs.testng)
}
