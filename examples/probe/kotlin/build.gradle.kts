plugins {
    kotlin("jvm") version "2.5.0"
}

dependencies {
    // An Android app takes the `aar` of the same version.
    implementation("net.java.dev.jna:jna:5.19.1")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20240303")
}

// The Cargo workspace.
val root = file("../../../Cargo.toml").parentFile
val library = file((System.getenv("CARGO_TARGET_DIR") ?: "$root/target") + "/debug/" + System.mapLibraryName("probe_uniffi"))
val buildLibrary by tasks.registering(Exec::class) {
    workingDir = root
    commandLine("cargo", "build", "--locked", "-p", "probe-uniffi")
}
val bindings = layout.buildDirectory.dir("bindings")
val writeBindings by tasks.registering(Exec::class) {
    dependsOn(buildLibrary)
    inputs.file(library)
    outputs.dir(bindings)
    workingDir = root
    commandLine("cargo", "run", "--locked", "-p", "probe-bindgen", "--", "generate", library, "--crate", "probe_notes", "--language", "kotlin", "--no-format", "--out-dir", bindings.get())
}
kotlin {
    sourceSets.main { kotlin.srcDir(writeBindings) }
}
tasks.test {
    inputs.file("../tests/round-trip.json")
    systemProperty("jna.library.path", library.parent)
    testLogging { events("passed", "failed") }
}
