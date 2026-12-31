plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "org.unisync.android"
    compileSdk = 35

    defaultConfig {
        applicationId = "org.unisync.android"
        minSdk = 26
        targetSdk = 35
        versionCode = 32
        versionName = "0.15.2"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"

        ndk {
            abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86_64")
        }
    }

    val releaseKeystore = System.getenv("UNISYNC_ANDROID_KEYSTORE")
    signingConfigs {
        if (!releaseKeystore.isNullOrBlank()) {
            create("unisyncRelease") {
                storeFile = file(releaseKeystore)
                storePassword = checkNotNull(System.getenv("UNISYNC_ANDROID_STORE_PASSWORD"))
                keyAlias = checkNotNull(System.getenv("UNISYNC_ANDROID_KEY_ALIAS"))
                keyPassword = checkNotNull(System.getenv("UNISYNC_ANDROID_KEY_PASSWORD"))
            }
        }
    }

    // Keep device fixtures out of the installed app's profile and keystore.
    testBuildType = "isolated"
    buildTypes {
        create("isolated") {
            initWith(getByName("debug"))
            applicationIdSuffix = ".isolated"
            matchingFallbacks += "debug"
        }
        release {
            signingConfig = signingConfigs.findByName("unisyncRelease")
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    testOptions {
        unitTests.isIncludeAndroidResources = true
        unitTests.all {
            // Robolectric loads multiple SDKs and the native graphics runtime in the same worker.
            it.maxHeapSize = "1g"
            it.testLogging.exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
        }
    }

    buildFeatures {
        aidl = true
        compose = true
        buildConfig = true
    }

    packaging {
        jniLibs {
            useLegacyPackaging = false
            excludes += listOf("**/libiroh.so", "**/libiroh_relay.so")
        }
    }
}

dependencies {
    implementation("cz.adaptech.tesseract4android:tesseract4android:4.9.0")
    implementation("dev.rikka.shizuku:api:13.1.5")
    implementation("dev.rikka.shizuku:provider:13.1.5")

    val composeBom = platform("androidx.compose:compose-bom:2024.12.01")
    implementation(composeBom)
    // Pinned to latest versions compatible with compileSdk 35 & AGP 8.7.3 (newer releases require SDK 36 / AGP 8.9+).
    //noinspection GradleDependency
    implementation("androidx.core:core-ktx:1.15.0")
    //noinspection GradleDependency
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.7")
    //noinspection GradleDependency
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.8.7")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.8.7")
    //noinspection GradleDependency
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-graphics")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material3:material3-window-size-class")
    implementation("androidx.compose.material:material-icons-extended")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.10.2")

    // FOSS CameraX + Pure-Java ZXing for QR scanning and encoding (zero Play Services)
    val cameraXVersion = "1.4.2"
    //noinspection GradleDependency
    implementation("androidx.camera:camera-core:$cameraXVersion")
    //noinspection GradleDependency
    implementation("androidx.camera:camera-camera2:$cameraXVersion")
    //noinspection GradleDependency
    implementation("androidx.camera:camera-lifecycle:$cameraXVersion")
    //noinspection GradleDependency
    implementation("androidx.camera:camera-view:$cameraXVersion")
    implementation("com.google.zxing:core:3.5.3")

    debugImplementation("androidx.compose.ui:ui-test-manifest")
    add("isolatedImplementation", "androidx.compose.ui:ui-test-manifest")
    testImplementation("androidx.compose.ui:ui-test-junit4")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.robolectric:robolectric:4.14.1")
    androidTestImplementation("androidx.test:runner:1.6.2")
    androidTestImplementation("androidx.test.ext:junit:1.2.1")
}

// Robolectric's own Maven downloader runs inside each test worker, outside the
// Gradle cache restored by CI. Resolve the test SDKs once before starting JUnit.
if (providers.environmentVariable("GITHUB_ACTIONS").orNull == "true") {
    // Match Robolectric 4.14.1's DefaultSdkProvider and the @Config SDKs in src/test.
    val testSdks = listOf(
        "9-robolectric-4913185-2-i7", // API 28
        "11-robolectric-6757853-i7", // API 30
        "14-robolectric-10818077-i7", // API 34
        "15-robolectric-12650502-i7" // API 35
    ).map { version ->
        // Resolve separately so Gradle doesn't select only the newest Android version.
        val sdk = dependencies.create("org.robolectric:android-all-instrumented:$version")
        configurations.detachedConfiguration(sdk).apply { isTransitive = false }
    }
    val sdkDir = layout.buildDirectory.dir("robolectric-sdks")
    val prepareRobolectricSdks by tasks.registering(Sync::class) {
        from(testSdks)
        into(sdkDir)
    }
    tasks.withType<Test>().configureEach {
        dependsOn(prepareRobolectricSdks)
        systemProperty("robolectric.dependency.dir", sdkDir.get().asFile.absolutePath)
    }
}
