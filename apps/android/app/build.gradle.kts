import java.time.Duration

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
    id("io.github.takahirom.roborazzi")
}

android {
    namespace = "com.zot24.skytrace"
    compileSdk = 35

    defaultConfig {
        applicationId = "com.zot24.skytrace"
        minSdk = 26
        targetSdk = 35
        versionCode = (findProperty("versionCode") as? String)?.toIntOrNull() ?: 1
        versionName = "1.0.0"
    }

    // One shared debug certificate so a GitHub release can update the last one.
    // Password is the public Android debug password. This is not a Play upload key.
    signingConfigs {
        getByName("debug") {
            storeFile = rootProject.file("debug.keystore")
            storePassword = "android"
            keyAlias = "androiddebugkey"
            keyPassword = "android"
            enableV1Signing = true
            enableV2Signing = true
            enableV3Signing = true
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.getByName("debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_21
        targetCompatibility = JavaVersion.VERSION_21
    }

    kotlinOptions {
        jvmTarget = "21"
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    // The screenshot tests draw the real screen on the JVM, so they need the app's resources and assets.
    testOptions {
        unitTests {
            isIncludeAndroidResources = true
        }
    }

    packaging {
        resources {
            excludes += "/META-INF/{AL2.0,LGPL2.1}"
        }
    }
}

val copyAirports = tasks.register<Copy>("copyAirports") {
    from(rootProject.layout.projectDirectory.file("../../public/airports.json"))
    // VRS standing data routes table (CC0), rebuilt by tools/update-vrs-routes.sh.
    from(rootProject.layout.projectDirectory.file("data/vrs-routes.txt.gz"))
    // Satellite style (EOxCloudless 2025, CC BY-NC-SA 4.0).
    from(rootProject.layout.projectDirectory.file("data/satellite.json"))
    into(layout.projectDirectory.dir("src/main/assets"))
}

tasks.named("preBuild").configure { dependsOn(copyAirports) }

// ContractTest reads the backend's replies from here, so a changed file runs the tests again.
// The tests take under a minute. One that stalls is failed by its own StallGuard rule; this ends a run that
// stalls anywhere else, well before the CI job's limit.
tasks.withType<Test>().configureEach {
    timeout.set(Duration.ofMinutes(20))
    inputs.dir(rootProject.layout.projectDirectory.dir("../../contract")).withPathSensitivity(PathSensitivity.RELATIVE)
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2024.12.01")
    implementation(composeBom)
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.9.3")
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.7")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.8.7")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.8.7")
    implementation("org.maplibre.gl:android-sdk:11.12.2")
    implementation("com.squareup.okhttp3:okhttp:4.12.0")
    implementation("androidx.datastore:datastore-preferences:1.1.1")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")
    implementation("androidx.glance:glance-appwidget:1.1.1")
    implementation("androidx.work:work-runtime-ktx:2.10.0")
    testImplementation("junit:junit:4.13.2")
    // Android ships org.json; unit tests only see stubs of it, so they need the real one to parse replies.
    testImplementation("org.json:json:20250517")
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:1.9.0")
    // Screenshot tests: Robolectric draws Compose on the JVM and Roborazzi writes and compares the images.
    testImplementation("org.robolectric:robolectric:4.14.1")
    testImplementation("io.github.takahirom.roborazzi:roborazzi:1.43.1")
    testImplementation("io.github.takahirom.roborazzi:roborazzi-compose:1.43.1")
    testImplementation("androidx.compose.ui:ui-test-junit4")
    // The view model schedules alert work as it starts; under Robolectric WorkManager has to be set up by hand.
    testImplementation("androidx.work:work-testing:2.10.0")
}
