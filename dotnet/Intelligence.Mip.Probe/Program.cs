using System.IO.Compression;
using System.Text.Json;
using Intelligence.Mip;
using Microsoft.InformationProtection;
using Microsoft.InformationProtection.File;

var input = JsonSerializer.Deserialize<string[]>(Console.ReadLine()!)!;
var root = Directory.CreateTempSubdirectory("orbit-mip-");
try
{
    MIP.Initialize(MipComponent.File);
    var info = new ApplicationInfo { ApplicationId = input[0], ApplicationName = "Intelligence Orbit", ApplicationVersion = "1.0" };
    var settings = new MipConfiguration(info, root.FullName, LogLevel.Error, false, CacheStorageType.InMemory);
    using var context = MIP.CreateMipContext(settings);
    var auth = new Delegated(input[2],input[3]);
    var options = new FileProfileSettings(context, CacheStorageType.InMemory, auth) { CanCacheLicenses = false };
    using var profile = await MIP.LoadFileProfileAsync(options);
    var engineSettings = new FileEngineSettings(input[1],auth,"","en-US") { Identity = new Identity(input[1]) };
    using var engine = await profile.AddEngineAsync(engineSettings);
    var labels = engine.SensitivityLabels.SelectMany(label => label.Children.Any() ? label.Children.AsEnumerable() : new[]{label})
        .Where(l=>l.IsActive && !l.HasAdhocProtection && !l.HasDoNotForwardProtection && !l.HasEncryptOnlyProtection && string.IsNullOrEmpty(l.DoubleKeyUrl)).ToArray();
    Console.WriteLine($"Compatible labels: {labels.Length}");
    var protect = labels.First(l=>l.HasRightsManagementPolicy);
    var release = labels.First(l=>!l.HasRightsManagementPolicy);
    var source = Path.Combine(root.FullName,"sample.docx");
    var encrypted = Path.Combine(root.FullName,"protected.docx");
    var result = Path.Combine(root.FullName,"result.docx");
    using (var archive = ZipFile.Open(source,ZipArchiveMode.Create))
    {
        void Add(string name, string content)
        {
            using var w = new StreamWriter(archive.CreateEntry(name).Open());
            w.Write(content);
        }
        Add("[Content_Types].xml","""<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>""");
        Add("_rels/.rels","""<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>""");
        Add("word/document.xml","""<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Orbit synthetic test</w:t></w:r></w:p></w:body></w:document>""");
    }
    var service = new MipFileProtection(engine, context);
    await service.ProtectAsync(source,encrypted,Guid.Parse(protect.Id));
    Console.WriteLine("Protection verified");
    await service.UnprotectAsync(encrypted,result,Guid.Parse(release.Id),"Synthetic Intelligence Orbit local round-trip test");
    using var zip = ZipFile.OpenRead(result);
    using var reader = new StreamReader(zip.GetEntry("word/document.xml")!.Open());
    if (!reader.ReadToEnd().Contains("Orbit synthetic test")) throw new InvalidDataException();
    Console.WriteLine("Decryption and content verified");
}
catch(Exception e)
{
    Console.Error.WriteLine($"MIP verification failed: {e.GetType().Name}, {e.InnerException?.GetType().Name}");
    Environment.ExitCode=1;
}
finally { root.Delete(true); }

sealed class Delegated(string policy,string rms) : IAuthDelegate, IConsentDelegate
{
    public string AcquireToken(Identity identity,string authority,string resource,string claims)
    {
        var audience = resource.TrimEnd('/').ToLowerInvariant();
        Console.Error.WriteLine($"SDK resource: {(Uri.TryCreate(audience,UriKind.Absolute,out var uri) ? uri.Host : "identifier")}, claims challenge: {!string.IsNullOrEmpty(claims)}");
        return audience switch {
            "https://syncservice.o365syncservice.com" => policy,
            "https://api.aadrm.com" or "https://aadrm.com" or "00000012-0000-0000-c000-000000000000" => rms,
            _ => throw new UnauthorizedAccessException()
        };
    }

    public Consent GetUserConsent(string url) =>
        Uri.TryCreate(url,UriKind.Absolute,out var uri) && uri.Scheme=="https" &&
        (uri.Host.EndsWith(".aadrm.com",StringComparison.OrdinalIgnoreCase) ||
         uri.Host.EndsWith(".o365syncservice.com",StringComparison.OrdinalIgnoreCase))
            ? Consent.Accept : Consent.Reject;
}
