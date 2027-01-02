using Microsoft.InformationProtection;
using Microsoft.InformationProtection.File;
using Microsoft.InformationProtection.Protection;

namespace Intelligence.Mip;

/// <summary>Applies and removes Microsoft Purview protection on local Office documents.</summary>
public sealed class MipFileProtection
{
    private readonly IFileEngine engine;
    private readonly MipContext context;

    /// <summary>Uses the host's policy-enabled file engine for the signed-in user.</summary>
    public MipFileProtection(IFileEngine engine, MipContext context)
    {
        ArgumentNullException.ThrowIfNull(engine);
        ArgumentNullException.ThrowIfNull(context);
        if (engine.Settings.ProtectionOnlyEngine ||
            !string.IsNullOrEmpty(engine.Settings.DelegatedUserEmail))
        {
            throw new ArgumentException("A policy-enabled engine for the signed-in user is required.", nameof(engine));
        }

        this.engine = engine;
        this.context = context;
    }

    /// <summary>Applies a published encryption label to an unprotected document.</summary>
    public Task ProtectAsync(string inputPath, string outputPath, Guid labelId)
    {
        return ApplyLabelAsync(inputPath, outputPath, labelId, protect: true, justification: null);
    }

    /// <summary>Removes label-based protection by applying a published, non-encrypting label.</summary>
    public Task UnprotectAsync(string inputPath, string outputPath, Guid replacementLabelId, string justification)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(justification);
        return ApplyLabelAsync(inputPath, outputPath, replacementLabelId, protect: false, justification);
    }

    private async Task ApplyLabelAsync(
        string inputPath, string outputPath, Guid labelId, bool protect, string? justification)
    {
        if (!OperatingSystem.IsLinux() ||
            System.Runtime.InteropServices.RuntimeInformation.ProcessArchitecture !=
                System.Runtime.InteropServices.Architecture.X64)
        {
            throw new PlatformNotSupportedException("This MIP package requires Ubuntu 24.04 x64.");
        }

        ArgumentException.ThrowIfNullOrWhiteSpace(inputPath);
        ArgumentException.ThrowIfNullOrWhiteSpace(outputPath);
        var source = Path.GetFullPath(inputPath);
        var destination = Path.GetFullPath(outputPath);
        var extension = Path.GetExtension(source).ToLowerInvariant();
        if (extension is not (".docx" or ".xlsx" or ".pptx") ||
            !string.Equals(Path.GetExtension(destination), extension, StringComparison.OrdinalIgnoreCase))
        {
            throw new ArgumentException("Use matching .docx, .xlsx, or .pptx file extensions.");
        }

        if (source == destination || System.IO.File.Exists(destination))
        {
            throw new IOException("The output must be a new file.");
        }

        if (labelId == Guid.Empty)
        {
            throw new ArgumentException("A published sensitivity label ID is required.", nameof(labelId));
        }

        var label = engine.GetLabelById(labelId.ToString("D"));
        if (label is null || !label.IsActive ||
            label.HasAdhocProtection || label.HasDoNotForwardProtection ||
            label.HasEncryptOnlyProtection || !string.IsNullOrEmpty(label.DoubleKeyUrl) ||
            label.HasRightsManagementPolicy != protect)
        {
            throw new InvalidOperationException("The requested label is unavailable or has incompatible protection settings.");
        }

        using var input = System.IO.File.OpenRead(source);
        var inputStatus = FileHandler.GetFileStatus(input, source, context);
        if (inputStatus.IsProtected() == protect || inputStatus.ContainsProtectedObjects())
        {
            throw new InvalidOperationException("The input protection state is incompatible with this operation.");
        }

        input.Position = 0;
        using var handler = await engine.CreateFileHandlerAsync(input, source, false).ConfigureAwait(false);
        if (!protect)
        {
            var protection = handler.Protection;
            if (protection is null ||
                !(protection.AccessCheck(Rights.Owner) ||
                  (protection.AccessCheck(Rights.Export) && protection.AccessCheck(Rights.Extract))))
            {
                throw new UnauthorizedAccessException("MIP requires OWNER or both EXPORT and EXTRACT rights.");
            }

            var current = handler.Label;
            if (current is null || !current.IsProtectionAppliedFromLabel ||
                !Guid.TryParse(current.Label.Id, out var currentId) || currentId == labelId)
            {
                throw new InvalidOperationException("Unprotection requires a different label on a label-protected file.");
            }
        }

        var options = new LabelingOptions { AssignmentMethod = AssignmentMethod.Standard };
        if (justification is not null)
        {
            options.IsDowngradeJustified = true;
            options.JustificationMessage = justification;
        }

        // Let the SDK evaluate the label change and all associated protection actions.
        handler.SetLabel(label, options, new ProtectionSettings());

        var temporaryPath = Path.Combine(Path.GetDirectoryName(destination)!, $".mip-{Guid.NewGuid():N}.tmp");
        var output = new FileStream(temporaryPath, new FileStreamOptions
        {
            Mode = FileMode.CreateNew,
            Access = FileAccess.ReadWrite,
            Share = FileShare.None,
            UnixCreateMode = UnixFileMode.UserRead | UnixFileMode.UserWrite
        });

        try
        {
            using (output)
            {
                if (!await handler.CommitAsync(output).ConfigureAwait(false) || output.Length == 0)
                {
                    throw new IOException("MIP did not commit an output document.");
                }

                output.Flush(flushToDisk: true);
                output.Position = 0;
                var status = FileHandler.GetFileStatus(output, destination, context);
                if (status.IsProtected() != protect || !status.IsLabeled() ||
                    (!protect && status.ContainsProtectedObjects()))
                {
                    throw new InvalidOperationException("MIP produced an unexpected protection state.");
                }

                output.Position = 0;
                using var verification = await engine.CreateFileHandlerAsync(output, destination, false)
                    .ConfigureAwait(false);
                if (!Guid.TryParse(verification.Label?.Label.Id, out var actualId) || actualId != labelId)
                {
                    throw new InvalidOperationException("MIP did not apply the requested sensitivity label.");
                }
            }

            System.IO.File.Move(temporaryPath, destination, overwrite: false);
            handler.NotifyCommitSuccessful(destination);
        }
        finally
        {
            System.IO.File.Delete(temporaryPath);
        }
    }
}
