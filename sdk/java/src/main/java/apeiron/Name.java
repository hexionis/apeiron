package apeiron;

import com.google.gson.JsonParseException;
import com.google.gson.TypeAdapter;
import com.google.gson.annotations.JsonAdapter;
import com.google.gson.stream.JsonReader;
import com.google.gson.stream.JsonToken;
import com.google.gson.stream.JsonWriter;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.HexFormat;
import org.jspecify.annotations.NullMarked;
import org.jspecify.annotations.Nullable;

/** A path or name as its bytes, which need not be UTF-8. */
@NullMarked
@JsonAdapter(Name.Adapter.class)
public final class Name {
    private final byte[] bytes;

    private Name(byte[] bytes) {
        this.bytes = bytes;
    }

    public static Name of(String text) {
        return new Name(text.getBytes(StandardCharsets.UTF_8));
    }

    public static Name of(byte[] bytes) {
        return new Name(bytes.clone());
    }

    public byte[] bytes() {
        return bytes.clone();
    }

    /** The name as text; bytes that are not UTF-8 are replaced. */
    @Override
    public String toString() {
        return new String(bytes, StandardCharsets.UTF_8);
    }

    @Override
    public boolean equals(@Nullable Object other) {
        return other instanceof Name name && Arrays.equals(bytes, name.bytes);
    }

    @Override
    public int hashCode() {
        return Arrays.hashCode(bytes);
    }

    /** Text, or {@code {"hex": …}} for bytes that are not UTF-8. */
    static final class Adapter extends TypeAdapter<@Nullable Name> {
        @Override
        public @Nullable Name read(JsonReader in) throws IOException {
            if (in.peek() == JsonToken.NULL) {
                in.nextNull();
                return null;
            }
            if (in.peek() == JsonToken.STRING) {
                return of(in.nextString());
            }
            in.beginObject();
            if (!in.nextName().equals("hex")) {
                throw new JsonParseException("a name is text or its bytes in hexadecimal");
            }
            Name name = new Name(HexFormat.of().parseHex(in.nextString()));
            in.endObject();
            return name;
        }

        @Override
        public void write(JsonWriter out, @Nullable Name name) throws IOException {
            if (name == null) {
                out.nullValue();
                return;
            }
            try {
                String text = StandardCharsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(name.bytes)).toString();
                out.value(text);
            } catch (CharacterCodingException e) {
                out.beginObject().name("hex").value(HexFormat.of().formatHex(name.bytes)).endObject();
            }
        }
    }
}
