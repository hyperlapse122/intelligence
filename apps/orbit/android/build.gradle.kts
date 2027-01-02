plugins {
    id("com.android.application") version "9.5.3"
    id("org.jetbrains.kotlin.plugin.compose") version "2.5.0"
}

providers.environmentVariable("ORBIT_BUILD_DIR").orNull?.let { layout.buildDirectory.set(file(it)) }

val firebaseAppId = providers.environmentVariable("ORBIT_FIREBASE_APP_ID").orNull
val firebaseProject = providers.environmentVariable("ORBIT_FIREBASE_PROJECT_ID").orNull
val firebaseApiKey = providers.environmentVariable("ORBIT_FIREBASE_API_KEY").orNull

android {
    namespace = "io.intelligence.orbit"
    compileSdk = 37
    defaultConfig {
        applicationId = "io.intelligence.orbit"
        minSdk = 28
        targetSdk = 37
        versionCode = 1
        versionName = "1.0"
        if (firebaseAppId != null && firebaseProject != null && firebaseApiKey != null) {
            resValue("string", "google_app_id", firebaseAppId)
            resValue("string", "project_id", firebaseProject)
            resValue("string", "google_api_key", firebaseApiKey)
            resValue("string", "gcm_defaultSenderId", firebaseAppId.split(':')[1])
        }
    }
    buildFeatures {
        compose = true
        resValues = true
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    implementation("androidx.activity:activity-compose:1.13.1")
    implementation("androidx.compose.material3:material3:1.4.0")
    implementation("androidx.compose.foundation:foundation:1.12.1")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.11.1")
    implementation("androidx.work:work-runtime-ktx:2.10.5")
    implementation("com.google.firebase:firebase-messaging:26.0.3")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20240303")
}
