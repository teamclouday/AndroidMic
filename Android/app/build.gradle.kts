import com.google.protobuf.gradle.id

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.compose.compiler)
    alias(libs.plugins.google.protobuf)
}

android {
    namespace = "io.github.teamclouday.androidMic"

    compileSdk {
        version = release(37)
    }
    defaultConfig {
        applicationId = "io.github.teamclouday.AndroidMic"
        minSdk = 24
        targetSdk = 37
        versionCode = 28
        versionName = "2.2.12"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"

        manifestPlaceholders["urlScheme"] = "androidmic"

        vectorDrawables.useSupportLibrary = true
        androidResources {
            generateLocaleConfig = true
        }

    }

    signingConfigs {
        create("release") {
            // on powershell
            // $env:KEY_ALIAS = "var"
            keyAlias = System.getenv("KEY_ALIAS")
            keyPassword = System.getenv("KEY_PASSWORD")
            storeFile = file("key.jks")
            storePassword = System.getenv("STORE_PASSWORD")
        }

        // need this because debug key is machine dependent
        create("nightly") {
            keyAlias = "key0"
            keyPassword = "123456"
            storeFile = file("nightly-signing-key.jks")
            storePassword = "123456"
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
            signingConfig = signingConfigs.getByName("release")
        }

        create("nightly") {
            initWith(getByName("release"))
            signingConfig = signingConfigs.getByName("nightly")
            applicationIdSuffix = ".nightly"
        }

        debug {
            applicationIdSuffix = ".debug"
            manifestPlaceholders["urlScheme"] = "androidmic-dev"
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_21
        targetCompatibility = JavaVersion.VERSION_21
    }


    buildFeatures {
        prefab = true
        compose = true
    }

    lint {
        abortOnError = false
        checkReleaseBuilds = false
    }

    dependenciesInfo {
        // Disables dependency metadata when building APKs.
        includeInApk = false
        // Disables dependency metadata when building Android App Bundles.
        includeInBundle = false
    }

//    packaging {
//        resources.excludes.add("google/protobuf/*.proto")
//    }

    sourceSets.named("main") {
        resources {
            directories.add(layout.projectDirectory.dir("src/main/proto").toString())
        }
    }
}

protobuf {
    protoc {
        artifact = "com.google.protobuf:protoc:3.25.5"
    }

    generateProtoTasks {
        all().forEach { task ->
            task.builtins {
                id("java") {
                    option("lite")
                }
            }
        }
    }
}

dependencies {
    // AndroidX Core
    implementation(libs.androidx.ktx)
    implementation(libs.androidx.viewmodel.compose)
    implementation(libs.runtime.ktx)
    implementation(libs.runtime.compose)
    implementation(libs.compose.activity)
    implementation(libs.datastore.preferences)


    val composeBom = platform(libs.compose.bom)

    // Compose
    implementation(composeBom)
    implementation(libs.compose.ui)
    implementation(libs.compose.material)
    implementation(libs.compose.material3)
    implementation(libs.compose.material.icons.extended)

    // Compose Debug
    implementation(libs.compose.ui.preview)
    debugImplementation(libs.androidx.ui.tooling)

    // Streaming
    implementation(libs.protobuf.java.lite)
    implementation(libs.protobuf.gradle.plugin)
    implementation(libs.iroh.android)

    // QR scanning
    implementation(libs.zxing.cpp)
    implementation(libs.camerax.core)
    implementation(libs.camerax.camera2)
    implementation(libs.camerax.lifecycle)
    implementation(libs.camerax.view)

    // unit test
    testImplementation(libs.test.junit.ktx)

    // integration test
    androidTestImplementation(composeBom)
    androidTestImplementation(libs.kotlinx.coroutines.test)
    androidTestImplementation(libs.androidx.runner)
}