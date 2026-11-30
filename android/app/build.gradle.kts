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

val secureLibs = layout.buildDirectory.dir("generated/secure/jniLibs")
val buildSecure by tasks.registering(Exec::class) {
    val root = rootProject.file("..")
    inputs.files(fileTree(root.resolve("secure/src")), fileTree(root.resolve("proto/src")),
        root.resolve("Cargo.toml"), root.resolve("Cargo.lock"), root.resolve("proto/Cargo.toml"),
        root.resolve("secure/Cargo.toml"), root.resolve("secure/build-android.sh"))
    inputs.property("ndkVersion", android.ndkVersion.orEmpty())
    outputs.dir(secureLibs)
    commandLine("sh", root.resolve("secure/build-android.sh"), androidComponents.sdkComponents.sdkDirectory.get().asFile.resolve("ndk/${android.ndkVersion}"), secureLibs.get().asFile)
}
android.sourceSets["main"].jniLibs.srcDir(secureLibs.get().asFile)
android.sourceSets["test"].kotlin.srcDir(rootProject.file("../secure/tests/kotlin"))
tasks.named("preBuild") { dependsOn(buildSecure) }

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
