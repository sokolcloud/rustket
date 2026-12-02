package rustket.version;

import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * The app's {@code versionName} and {@code versionCode}, from the workspace version of the root
 * {@code Cargo.toml} and the build number of a release (Gradle property
 * {@code rustket.buildNumber}, 1 to 99; the tag {@code android-v<version>-<build>}).
 *
 * <p>With a build number: {@code versionName} is {@code <version>+<build>} and
 * {@code versionCode} is {@code major * 1_000_000 + minor * 10_000 + patch * 100 + build}, so a
 * later version or build always has a larger code. Without one the build is an ordinary one:
 * the workspace version as it is and version code 1.
 */
public final class AppVersion {
    public static final int MIN_BUILD = 1;
    public static final int MAX_BUILD = 99;
    /** Minor and patch each have two decimal digits of the version code. */
    public static final int MAX_MINOR_PATCH = 99;
    /** The largest version code Google Play accepts. */
    public static final long MAX_VERSION_CODE = 2_100_000_000L;

    private static final Pattern RELEASE =
            Pattern.compile("(0|[1-9][0-9]{0,8})\\.(0|[1-9][0-9]{0,8})\\.(0|[1-9][0-9]{0,8})");
    private static final Pattern BUILD = Pattern.compile("[1-9][0-9]?");

    private final String name;
    private final int code;

    private AppVersion(String name, int code) {
        this.name = name;
        this.code = code;
    }

    public String getName() {
        return name;
    }

    public int getCode() {
        return code;
    }

    /**
     * @param workspaceVersion {@code [workspace.package] version} of the root Cargo.toml
     * @param buildNumber the build number, or {@code null} for an ordinary build
     * @throws IllegalArgumentException when a release cannot be numbered
     */
    public static AppVersion of(String workspaceVersion, String buildNumber) {
        if (buildNumber == null) {
            return new AppVersion(workspaceVersion, 1);
        }
        if (!BUILD.matcher(buildNumber).matches()) {
            throw new IllegalArgumentException(
                    "rustket.buildNumber must be a number from " + MIN_BUILD + " to " + MAX_BUILD
                            + " without leading zeros, got \"" + buildNumber + "\"");
        }
        Matcher m = RELEASE.matcher(workspaceVersion);
        if (!m.matches()) {
            throw new IllegalArgumentException(
                    "the workspace version \"" + workspaceVersion + "\" is not MAJOR.MINOR.PATCH; "
                            + "a release build (rustket.buildNumber) needs a plain version: "
                            + "a pre-release or build suffix has no place in the version code");
        }
        long major = Long.parseLong(m.group(1));
        long minor = Long.parseLong(m.group(2));
        long patch = Long.parseLong(m.group(3));
        if (minor > MAX_MINOR_PATCH || patch > MAX_MINOR_PATCH) {
            throw new IllegalArgumentException(
                    "the workspace version " + workspaceVersion + " has a minor or patch number above "
                            + MAX_MINOR_PATCH + ": its version code would overlap the next minor or "
                            + "major version");
        }
        long code = major * 1_000_000L + minor * 10_000L + patch * 100L + Long.parseLong(buildNumber);
        if (code > MAX_VERSION_CODE) {
            throw new IllegalArgumentException(
                    "the version code " + code + " of " + workspaceVersion + "+" + buildNumber
                            + " is above Google Play's limit " + MAX_VERSION_CODE);
        }
        return new AppVersion(workspaceVersion + "+" + buildNumber, (int) code);
    }
}
