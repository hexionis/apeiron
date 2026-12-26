using System.Reflection;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace Apeiron;

/// <summary>Any error from Apeiron. Catch one kind of it with
/// <c>catch (ApeironException e) when (e.Kind == ErrorKind.NotFound)</c>.</summary>
public sealed class ApeironException(int code, ErrorKind kind, string message, string? path = null)
    : Exception(message)
{
    /// <summary>The stable number of the error (docs/API.md §8.6).</summary>
    public int Code { get; } = code;

    public ErrorKind Kind { get; } = kind;

    /// <summary>The path it is about.</summary>
    public string? Path { get; } = path;
}

/// <summary>A path or name as its bytes, which need not be UTF-8. A string is
/// taken as one.</summary>
[JsonConverter(typeof(NameConverter))]
public readonly struct Name(ReadOnlyMemory<byte> bytes) : IEquatable<Name>
{
    public ReadOnlyMemory<byte> Bytes { get; } = bytes;

    public static implicit operator Name(string text) => new(Encoding.UTF8.GetBytes(text));

    /// <summary>The name as text; bytes that are not UTF-8 are replaced.</summary>
    public override string ToString() => Encoding.UTF8.GetString(Bytes.Span);

    public bool Equals(Name other) => Bytes.Span.SequenceEqual(other.Bytes.Span);

    public override bool Equals(object? other) => other is Name name && Equals(name);

    public override int GetHashCode()
    {
        var hash = new HashCode();
        hash.AddBytes(Bytes.Span);
        return hash.ToHashCode();
    }

    public static bool operator ==(Name a, Name b) => a.Equals(b);

    public static bool operator !=(Name a, Name b) => !a.Equals(b);
}

/// <summary>Text, or <c>{"hex": …}</c> for bytes that are not UTF-8.</summary>
internal sealed class NameConverter : JsonConverter<Name>
{
    public override Name Read(ref Utf8JsonReader reader, Type type, JsonSerializerOptions options)
    {
        if (reader.TokenType == JsonTokenType.String)
        {
            return reader.GetString()!;
        }
        using var value = JsonDocument.ParseValue(ref reader);
        return new(Convert.FromHexString(value.RootElement.GetProperty("hex").GetString()!));
    }

    public override void Write(Utf8JsonWriter writer, Name value, JsonSerializerOptions options)
    {
        if (System.Text.Unicode.Utf8.IsValid(value.Bytes.Span))
        {
            writer.WriteStringValue(value.Bytes.Span);
            return;
        }
        writer.WriteStartObject();
        writer.WriteString("hex", Convert.ToHexStringLower(value.Bytes.Span));
        writer.WriteEndObject();
    }
}

/// <summary>An enumeration as its text; a text that is not known is <c>Unknown</c>.</summary>
internal sealed class EnumText<T> : JsonConverter<T>
    where T : struct, Enum
{
    private static readonly Dictionary<string, T> Values = typeof(T)
        .GetFields(BindingFlags.Public | BindingFlags.Static)
        .Where(f => f.IsDefined(typeof(JsonStringEnumMemberNameAttribute)))
        .ToDictionary(
            f => f.GetCustomAttribute<JsonStringEnumMemberNameAttribute>()!.Name,
            f => (T)f.GetValue(null)!
        );

    private static readonly Dictionary<T, string> Texts = Values.ToDictionary(v => v.Value, v => v.Key);

    public override T Read(ref Utf8JsonReader reader, Type type, JsonSerializerOptions options) =>
        Values.GetValueOrDefault(reader.GetString()!);

    public override void Write(Utf8JsonWriter writer, T value, JsonSerializerOptions options) =>
        writer.WriteStringValue(
            Texts.TryGetValue(value, out var text) ? text : throw new JsonException($"{value} is not a value to send")
        );
}
