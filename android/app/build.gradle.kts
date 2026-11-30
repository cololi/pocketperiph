plugins { alias(libs.plugins.android.application) }

android {
    namespace = "dev.pocketperiph"
    compileSdk = 35
    defaultConfig {
        applicationId = "dev.pocketperiph"
        minSdk = 29
        targetSdk = 35
        versionCode = 1
        versionName = "0.1"
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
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
