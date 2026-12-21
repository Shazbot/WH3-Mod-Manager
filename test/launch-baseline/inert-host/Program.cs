using System.Text.Json;

var fixtureRoot = Environment.GetEnvironmentVariable("WHMM_INERT_HOST_ROOT");
var callRecord = Environment.GetEnvironmentVariable("WHMM_INERT_HOST_RECORD");
if (string.IsNullOrWhiteSpace(fixtureRoot) || !Path.IsPathFullyQualified(fixtureRoot))
{
    Console.Error.WriteLine("WHMM_INERT_HOST_ROOT must name an absolute disposable fixture directory.");
    return 2;
}
fixtureRoot = Path.GetFullPath(fixtureRoot);
if (!Directory.Exists(fixtureRoot) || File.GetAttributes(fixtureRoot).HasFlag(FileAttributes.ReparsePoint))
{
    Console.Error.WriteLine("The fixture root must be an existing directory.");
    return 2;
}

bool IsInsideFixture(string candidate)
{
    if (!Path.IsPathFullyQualified(candidate)) return false;
    var full = Path.GetFullPath(candidate);
    var relative = Path.GetRelativePath(fixtureRoot, full);
    if (relative is "." or ".." || relative.StartsWith(".." + Path.DirectorySeparatorChar, StringComparison.Ordinal)
        || Path.IsPathFullyQualified(relative))
        return false;
    var segmentPath = fixtureRoot;
    foreach (var segment in relative.Split(Path.DirectorySeparatorChar))
    {
        segmentPath = Path.Combine(segmentPath, segment);
        try
        {
            if (File.GetAttributes(segmentPath).HasFlag(FileAttributes.ReparsePoint)) return false;
        }
        catch (FileNotFoundException) { }
        catch (DirectoryNotFoundException) { }
    }
    return true;
}

void Record(object entry)
{
    if (string.IsNullOrWhiteSpace(callRecord) || !IsInsideFixture(callRecord)) return;
    Directory.CreateDirectory(Path.GetDirectoryName(callRecord)!);
    File.AppendAllText(callRecord, JsonSerializer.Serialize(entry) + Environment.NewLine);
}

// Test-only inert WH3AssetHost stand-in. It never parses or changes pack contents;
// --request copies the source bytes to the requested output and reports that result.
if (args.Length == 1 && args[0] == "--version")
{
    Record(new { command = "version" });
    Console.WriteLine("WH3AssetHost 0.6.0+t6-inert output=1 scan=1 check=1");
    return 0;
}

if (args.Length == 2 && args[0] == "optimize" && args[1] == "--check-dds")
{
    Record(new { command = "check-dds" });
    Console.WriteLine("{\"type\":\"result\",\"status\":\"succeeded\"}");
    return 0;
}

if (args.Length >= 3 && args[0] == "optimize" && args[1] == "--request")
{
    try
    {
        if (!IsInsideFixture(args[2]))
            throw new InvalidDataException("Request path must stay inside WHMM_INERT_HOST_ROOT");
        using var request = JsonDocument.Parse(File.ReadAllText(args[2]));
        var root = request.RootElement;
        var source = root.GetProperty("sourcePackPath").GetString();
        var output = root.GetProperty("outputPackPath").GetString();
        if (string.IsNullOrWhiteSpace(source) || string.IsNullOrWhiteSpace(output))
            throw new InvalidDataException("request source/output path missing");
        if (!IsInsideFixture(source) || !IsInsideFixture(output))
            throw new InvalidDataException("request source/output paths must stay inside WHMM_INERT_HOST_ROOT");
        Record(new { command = "optimize", sourcePackPath = source, outputPackPath = output });
        Directory.CreateDirectory(Path.GetDirectoryName(output)!);
        File.Copy(source, output, overwrite: true);
        Console.WriteLine("{\"type\":\"result\",\"status\":\"succeeded\",\"hostVersion\":\"WH3AssetHost 0.6.0+t6-inert\",\"outputVersion\":1,\"summary\":{},\"consumerPacks\":[]}");
        return 0;
    }
    catch (Exception error)
    {
        Console.Error.WriteLine(error.Message);
        Console.WriteLine(JsonSerializer.Serialize(new { type = "error", message = error.Message }));
        return 1;
    }
}

Console.Error.WriteLine("Usage: WH3AssetHost --version | optimize --check-dds | optimize --request <file>");
return 2;
