using System.Runtime.CompilerServices;
using System.Text.Json;
using System.Text.Json.Nodes;
using Apeiron;
using Xunit;

namespace Tests;

/// <summary>The shared scenarios (docs/SDK.md §6).</summary>
public sealed class ConformanceTests
{
    private static string Folder([CallerFilePath] string here = "") =>
        Path.GetFullPath(Path.Combine(Path.GetDirectoryName(here)!, "../../conformance"));

    public static TheoryData<string> Scenarios() =>
        [.. Directory.GetFiles(Folder(), "*.json").Select(f => Path.GetFileName(f))];

    [Fact]
    public void ThereAreScenarios() => Assert.True(Scenarios().Count >= 4);

    [Theory]
    [MemberData(nameof(Scenarios))]
    public void Holds(string file)
    {
        var tmp = Directory.CreateTempSubdirectory("apeiron-");
        var quoted = JsonSerializer.Serialize(tmp.FullName)[1..^1];
        var text = File.ReadAllText(Path.Combine(Folder(), file)).Replace("$TMP", quoted);
        Repository? repo = null;
        try
        {
            foreach (var step in JsonNode.Parse(text)!["steps"]!.AsArray())
            {
                var at = step!.ToJsonString();
                var expected = step["error"]?.GetValue<string>();
                JsonElement? result = null;
                try
                {
                    result = Run(step.AsObject(), tmp.FullName, ref repo);
                }
                catch (ApeironException e)
                {
                    var kind = JsonSerializer.Serialize(e.Kind);
                    Assert.True(kind == $"\"{expected}\"", $"{at}: {kind} {e.Message}");
                    continue;
                }
                Assert.True(expected is null, $"{at}: expected an error");
                if (step["expect"] is { } expect)
                {
                    Assert.True(Has(JsonNode.Parse(result!.Value.GetRawText()), expect), $"{at}\ngot {result}");
                }
            }
        }
        finally
        {
            repo?.Dispose();
            tmp.Delete(true);
        }
    }

    private static JsonElement? Run(JsonObject step, string tmp, ref Repository? repo)
    {
        string? Text(string key) => step[key]?.GetValue<string>();
        string At(string name) => Path.Combine(tmp, name);
        var password = Text("password");
        if (Text("write") is { } write)
        {
            Directory.CreateDirectory(Path.GetDirectoryName(At(write))!);
            File.WriteAllText(At(write), Text("text"));
        }
        else if (Text("remove") is { } remove)
        {
            File.Delete(At(remove));
        }
        else if (Text("read") is { } read)
        {
            Assert.Equal(Text("text"), File.ReadAllText(At(read)));
        }
        else if (Text("init") is { } init)
        {
            repo?.Dispose();
            repo = null;
            var key = "none";
            repo = password is null
                ? Repository.Init(At(init))
                : Repository.InitEncrypted(At(init), password, out key);
            Assert.NotEmpty(key);
        }
        else if (Text("open") is { } open)
        {
            var next = Repository.Open(At(open), password);
            repo?.Dispose();
            repo = next;
        }
        else if (Text("call") is { } call)
        {
            return repo!.Call(call, step["request"]);
        }
        else if (Text("start") is { } start)
        {
            using var job = repo!.Start(start, step["request"]);
            return job.Wait();
        }
        else
        {
            Assert.Fail($"unknown step {step}");
        }
        return null;
    }

    /// <summary>Whether <paramref name="got"/> has everything in
    /// <paramref name="want"/>: objects by key, lists element by element with
    /// the same length, other values by equality.</summary>
    private static bool Has(JsonNode? got, JsonNode? want) =>
        want switch
        {
            JsonObject o => got is JsonObject g && o.All(kv => g.ContainsKey(kv.Key) && Has(g[kv.Key], kv.Value)),
            JsonArray a => got is JsonArray g && g.Count == a.Count && a.Zip(g).All(p => Has(p.Second, p.First)),
            _ => JsonNode.DeepEquals(got, want),
        };
}
