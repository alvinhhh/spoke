// Inspect the published assembly without executing any of its code.
using System;
using System.IO;
using System.Collections.Generic;
using System.Reflection.Metadata;
using System.Reflection.PortableExecutable;

public static class SpokePackageMetadata
{
    public static Dictionary<string, string> Read(string path)
    {
        using var stream = File.OpenRead(path);
        using var image = new PEReader(stream);
        var metadata = image.GetMetadataReader();
        var assembly = metadata.GetAssemblyDefinition();
        if (metadata.GetString(assembly.Name) != "SpokeMail")
            throw new InvalidDataException("The package does not contain the Spoke mail client.");

        var values = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (var handle in assembly.GetCustomAttributes())
        {
            var attribute = metadata.GetCustomAttribute(handle);
            if (attribute.Constructor.Kind != HandleKind.MemberReference) continue;
            var constructor = metadata.GetMemberReference((MemberReferenceHandle)attribute.Constructor);
            if (constructor.Parent.Kind != HandleKind.TypeReference) continue;
            var type = metadata.GetTypeReference((TypeReferenceHandle)constructor.Parent);
            if (metadata.GetString(type.Namespace) != "System.Reflection" ||
                metadata.GetString(type.Name) != "AssemblyMetadataAttribute") continue;
            var data = metadata.GetBlobReader(attribute.Value);
            if (data.ReadUInt16() != 1) throw new InvalidDataException("Invalid assembly metadata.");
            var key = data.ReadSerializedString();
            var value = data.ReadSerializedString();
            if (key == "SpokeFixture")
                throw new InvalidDataException("The package contains a benchmark client.");
            if (key == "GoogleClientId" || key == "MicrosoftClientId")
            {
                if (!values.TryAdd(key, value ?? ""))
                    throw new InvalidDataException("Duplicate provider registration.");
            }
        }
        return values;
    }
}
