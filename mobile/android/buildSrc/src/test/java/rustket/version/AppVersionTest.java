package rustket.version;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertThrows;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class AppVersionTest {
    private static int code(String version, String build) {
        return AppVersion.of(version, build).getCode();
    }

    private static void refused(String version, String build) {
        assertThrows(IllegalArgumentException.class, () -> AppVersion.of(version, build));
    }

    @Test
    public void withoutBuildNumberTheBuildIsOrdinary() {
        AppVersion v = AppVersion.of("0.4.0", null);
        assertEquals("0.4.0", v.getName());
        assertEquals(1, v.getCode());
        // Not checked: today's builds of any workspace version keep working.
        assertEquals(1, code("1.0.0-beta.1", null));
        assertEquals(1, code("0.4.100", null));
    }

    @Test
    public void releaseNameAndCode() {
        AppVersion v = AppVersion.of("0.4.0", "1");
        assertEquals("0.4.0+1", v.getName());
        assertEquals(40_001, v.getCode());
        assertEquals(1_02_03_04, code("1.2.3", "4"));
        assertEquals(12_34_56_78, code("12.34.56", "78"));
    }

    @Test
    public void buildNumberEdges() {
        assertEquals(40_001, code("0.4.0", "1"));
        assertEquals(40_099, code("0.4.0", "99"));
        refused("0.4.0", "0");
        refused("0.4.0", "100");
        refused("0.4.0", "-1");
        refused("0.4.0", "01");
        refused("0.4.0", "");
        refused("0.4.0", " 1");
        refused("0.4.0", "1a");
    }

    @Test
    public void neverBackwards() {
        assertTrue(code("0.4.0", "99") < code("0.4.1", "1"));
        assertTrue(code("0.4.99", "99") < code("0.5.0", "1"));
        assertTrue(code("0.99.99", "99") < code("1.0.0", "1"));
        assertTrue(code("0.0.0", "1") > 0);
    }

    @Test
    public void minorAndPatchMustNotOverflow() {
        assertEquals(99_99_99, code("0.99.99", "99"));
        refused("0.4.100", "1");
        refused("0.100.0", "1");
    }

    @Test
    public void playLimit() {
        assertEquals(2_099_999_999, code("2099.99.99", "99"));
        refused("2100.0.0", "1");
        refused("999999999.0.0", "1");
    }

    @Test
    public void onlyPlainVersions() {
        refused("0.5.0-beta.1", "1");
        refused("0.5.0+meta", "1");
        refused("0.5", "1");
        refused("v0.5.0", "1");
        refused("00.5.0", "1");
        refused("0.5.0 ", "1");
    }
}
