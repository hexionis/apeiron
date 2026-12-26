package apeiron;

import apeiron.Types.ErrorInfo;
import apeiron.Types.ErrorKind;
import org.jspecify.annotations.NullMarked;
import org.jspecify.annotations.Nullable;

/** Any error from Apeiron; each kind of it is a class of its own. */
@NullMarked
public class ApeironException extends RuntimeException {
    private static final long serialVersionUID = 1;

    private final int code;
    private final @Nullable ErrorKind kind;
    private final @Nullable String path;

    ApeironException(ErrorInfo error) {
        super(error.message());
        code = error.code();
        kind = error.kind();
        path = error.path();
    }

    /** The stable number of the error (docs/API.md §8.6). */
    public int code() {
        return code;
    }

    /** Its kind; null for one that a later version of the library added. */
    public @Nullable ErrorKind kind() {
        return kind;
    }

    /** The path it is about. */
    public @Nullable String path() {
        return path;
    }

    static ApeironException of(ErrorInfo error) {
        return switch (error.kind()) {
            case null -> new ApeironException(error);
            case IO -> new Io(error);
            case NOT_FOUND -> new NotFound(error);
            case ALREADY_EXISTS -> new AlreadyExists(error);
            case INVALID_INPUT -> new InvalidInput(error);
            case AMBIGUOUS -> new Ambiguous(error);
            case CORRUPT -> new Corrupt(error);
            case LOCKED -> new Locked(error);
            case CONFLICT -> new Conflict(error);
            case CANCELLED -> new Cancelled(error);
            case UNSUPPORTED -> new Unsupported(error);
            case INTERNAL -> new Internal(error);
            case KEY -> new Password(error);
        };
    }

    public static final class Io extends ApeironException {
        private static final long serialVersionUID = 1;

        Io(ErrorInfo error) {
            super(error);
        }
    }

    public static final class NotFound extends ApeironException {
        private static final long serialVersionUID = 1;

        NotFound(ErrorInfo error) {
            super(error);
        }
    }

    public static final class AlreadyExists extends ApeironException {
        private static final long serialVersionUID = 1;

        AlreadyExists(ErrorInfo error) {
            super(error);
        }
    }

    public static final class InvalidInput extends ApeironException {
        private static final long serialVersionUID = 1;

        InvalidInput(ErrorInfo error) {
            super(error);
        }
    }

    public static final class Ambiguous extends ApeironException {
        private static final long serialVersionUID = 1;

        Ambiguous(ErrorInfo error) {
            super(error);
        }
    }

    public static final class Corrupt extends ApeironException {
        private static final long serialVersionUID = 1;

        Corrupt(ErrorInfo error) {
            super(error);
        }
    }

    public static final class Locked extends ApeironException {
        private static final long serialVersionUID = 1;

        Locked(ErrorInfo error) {
            super(error);
        }
    }

    public static final class Conflict extends ApeironException {
        private static final long serialVersionUID = 1;

        Conflict(ErrorInfo error) {
            super(error);
        }
    }

    public static final class Cancelled extends ApeironException {
        private static final long serialVersionUID = 1;

        Cancelled(ErrorInfo error) {
            super(error);
        }
    }

    public static final class Unsupported extends ApeironException {
        private static final long serialVersionUID = 1;

        Unsupported(ErrorInfo error) {
            super(error);
        }
    }

    public static final class Internal extends ApeironException {
        private static final long serialVersionUID = 1;

        Internal(ErrorInfo error) {
            super(error);
        }
    }

    /** The repository is encrypted, and the password or recovery key is missing or wrong. */
    public static final class Password extends ApeironException {
        private static final long serialVersionUID = 1;

        Password(ErrorInfo error) {
            super(error);
        }
    }
}
