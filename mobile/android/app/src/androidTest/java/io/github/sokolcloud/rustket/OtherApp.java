package io.github.sokolcloud.rustket;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;

/**
 * Another app's screen that starts the app's activity for a result, with the link it was given,
 * and closes with that activity. Java for the reason {@link StandInBrowser} gives.
 */
public class OtherApp extends Activity {
    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        if (state != null || getIntent().getData() == null) return;
        startActivityForResult(
            new Intent(Intent.ACTION_VIEW, getIntent().getData())
                .setClassName("io.github.sokolcloud.rustket", "io.github.sokolcloud.rustket.MainActivity"),
            1);
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        finish();
    }
}
