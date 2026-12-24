package io.github.sokolcloud.rustket;

import android.app.Service;
import android.content.Intent;
import android.os.IBinder;

/** Says by its manifest entry that {@link StandInBrowser} has Auth Tabs; never bound. */
public class StandInBrowserService extends Service {
    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
