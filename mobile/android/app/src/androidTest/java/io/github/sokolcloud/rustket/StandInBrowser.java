package io.github.sokolcloud.rustket;

import android.app.Activity;
import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;

/**
 * A browser whose Auth Tab ends at once: with the login link its page's "return" parameter holds,
 * or, without one, as closed by the user. Opened any other way it only closes. Java without the
 * Kotlin library: it runs in the test package's own process, where the app's classes are not.
 */
public class StandInBrowser extends Activity {
    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        Intent intent = getIntent();
        String scheme = intent.getStringExtra("androidx.browser.auth.extra.REDIRECT_SCHEME");
        Uri page = intent.getData();
        String back = page == null ? null : page.getQueryParameter("return");
        boolean authTab = intent.getBooleanExtra("androidx.browser.auth.extra.LAUNCH_AUTH_TAB", false);
        if (authTab && back != null && back.startsWith(scheme + "://")) {
            setResult(RESULT_OK, new Intent().setData(Uri.parse(back)));
        } else {
            setResult(RESULT_CANCELED);
        }
        finish();
    }
}
