# Intelligence .NET

Build `dotnet build apps/orbit/dotnet/Intelligence.sln -c Release` from the repository root. Reference [Intelligence.Mip](Intelligence.Mip/Intelligence.Mip.csproj) from the application that owns authentication and policy consent. The [probe](Intelligence.Mip.Probe/Orbit.Probe.csproj) is a separate verification executable. The native SDK targets Ubuntu 24.04 x64. See [permissions and verification](Intelligence.Mip/README.md) before using a tenant.
