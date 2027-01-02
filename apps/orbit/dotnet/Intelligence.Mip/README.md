# Microsoft Purview file protection

`Intelligence.Mip` is a .NET 8 library for local `.docx`, `.xlsx`, and `.pptx` files.
It uses Microsoft's MIP File SDK 1.18.148 for Ubuntu 24.04 x64. Install the
native prerequisites on the host and project-reference
`Intelligence.Mip.csproj`. [Microsoft's SDK setup and platform requirements](https://learn.microsoft.com/en-us/information-protection/develop/setup-configure-mip)

## Configure the host

- Register the host application in Microsoft Entra. Configure delegated
  `UnifiedPolicy.User.Read` for Microsoft Information Protection Sync Service and
  `user_impersonation` for Azure Rights Management Services. Obtain the required
  tenant consent. [Microsoft's Entra setup](https://learn.microsoft.com/en-us/information-protection/develop/setup-configure-mip)
- Publish an active file sensitivity label with administrator-defined Azure
  Rights Management encryption. For decryption, also publish an approved label
  that applies no encryption. The caller must supply a real downgrade
  justification. [Microsoft's label justification guidance](https://learn.microsoft.com/en-us/information-protection/develop/concept-justification)
- Bind the SDK auth delegate and engine to the same signed-in user. Acquire
  tokens through the host's Entra sign-in, such as MSAL.NET delegated auth, and
  honor the SDK's authority, resource, and claims requests within the host's
  approved tenant and cloud. Use an account without Rights Management
  super-user privileges. Keep tokens and account credentials in the host's
  identity provider. Use a consent delegate that rejects service URLs unless
  they are approved by the host. [Microsoft's File SDK initialization quickstart](https://learn.microsoft.com/en-us/information-protection/develop/quick-app-initialization-csharp)

## Use

Initialize MIP once per process. The host owns the SDK context, profile, engine,
authentication and consent delegates, and their lifetime. Use the same context
to create the profile and to construct `MipFileProtection`. Keep the context
and engine alive until both operations complete.

```csharp
using Intelligence.Mip;
using Microsoft.InformationProtection;
using Microsoft.InformationProtection.File;

// authDelegate and consentDelegate come from the host.
// appInfo is the host's Entra application ID, display name, and version.
MIP.Initialize(MipComponent.File);
var config = new MipConfiguration(
    appInfo, privateMipDataDirectory, LogLevel.Error, false, CacheStorageType.InMemory);
using var context = MIP.CreateMipContext(config);
var profileSettings = new FileProfileSettings(context, CacheStorageType.InMemory, consentDelegate)
{
    CanCacheLicenses = false
};
using var profile = await MIP.LoadFileProfileAsync(profileSettings);
var engineSettings = new FileEngineSettings(signedInUserEmail, authDelegate, "", "en-US")
{
    Identity = new Identity(signedInUserEmail)
};
using var engine = await profile.AddEngineAsync(engineSettings);

var protection = new MipFileProtection(engine, context);
await protection.ProtectAsync("report.docx", "report-protected.docx", encryptionLabelId);
await protection.UnprotectAsync(
    "report-protected.docx", "report-released.docx", releaseLabelId, userJustification);
```

The label IDs are `Guid` values from the user's published Purview policy.
`UnprotectAsync` requires `OWNER` or both `EXPORT` and `EXTRACT`, checked by the
SDK against the input's protection license. It asks the SDK to apply the
replacement label with standard assignment and the supplied justification.
The output must carry the requested label and have the expected protection state
before the library publishes it. [Microsoft's file handler guidance](https://learn.microsoft.com/en-us/information-protection/develop/concept-handler-file-csharp) and [Microsoft's access check guidance](https://learn.microsoft.com/en-us/information-protection/develop/concept-accesscheck)

## Output and limits

- Use trusted local input files and keep them stable during the operation.
  Provide a private destination directory with an existing parent and a new
  filename. The library stages output there with mode `0600`, then moves the
  verified file into place without overwriting a destination. Abrupt termination
  can leave a private `.mip-*.tmp` file that requires cleanup. Keep the SDK
  working directory private too.
- A successful unprotection creates a plaintext Office document with its
  replacement sensitivity label. Treat that file as sensitive. This library
  does not extract text, feed the indexing pipeline, or store credentials.
- Unprotection is limited to label-based protection that the SDK can replace
  with a published non-encrypting label. Supported protection is limited to
  administrator-defined Azure Rights Management labels for the three file types
  above. Email, PDF, generic protected containers, user-defined permissions,
  and Double Key Encryption are outside the supported workflow.
- SDK errors and access denials propagate to the caller. The SDK receives a
  commit notification after the verified file reaches its destination, so a
  notification error can leave a completed file at that path.

## Build and verification

From the repository root, build with the .NET 8 or later SDK. Disable SourceLink's
source-control query for this SHA-256 Git checkout because the installed
SourceLink GitHub target expects a 40-character revision.

```sh
dotnet build apps/orbit/dotnet/Intelligence.Mip/Intelligence.Mip.csproj \
  --artifacts-path /tmp/mip-build -p:EnableSourceControlManagerQueries=false
```

The Microsoft package uses a legacy NuGet asset path. The projects download the
package and explicitly reference its managed assembly and Ubuntu x64 native libraries. A live round-trip
and a denied-user check require a configured Microsoft 365 tenant and the native
Ubuntu runtime.

## Delegated verification for Intelligence Orbit

Use a single-tenant public client with the two delegated permissions above.
Register http://127.0.0.1:8765/callback/mip and sign into Azure CLI with the
same tenant user. Stop other local listeners on port 8765. The test uses
the policy service and https://aadrm.com/user_impersonation sequentially.
The client checks the tenant and object ID for both responses and passes
the tokens to the trusted probe through standard input. It does not persist
a token cache. Install the optional MSAL dependency in a private environment.

```sh
python -m pip install -r apps/orbit/dotnet/Intelligence.Mip/requirements.txt
dotnet build apps/orbit/dotnet/Intelligence.Mip.Probe/Orbit.Probe.csproj --artifacts-path /tmp/orbit-probe -p:EnableSourceControlManagerQueries=false
python apps/orbit/dotnet/Intelligence.Mip/verify.py "$CLIENT_ID" --probe /tmp/orbit-probe/bin/Orbit.Probe/debug/Orbit.Probe
```

Open the printed local address. The probe selects the first compatible
active protection and release labels, applies them only to its own synthetic
Word document, checks the recovered text, and removes its temporary files.
A successful run confirms the current user's round trip only. The service
may record the labeling and downgrade events. Omit --probe to check
delegated authorization alone. Never supply an untrusted probe executable.

For a phone on the same tailnet, use --origin with the exact HTTPS origin
of a temporary Tailscale Serve proxy to the loopback listener. Register
that origin plus /callback/mip first. Stop Serve and remove the temporary
redirect after the test. Do not expose the workspace or use Funnel.
