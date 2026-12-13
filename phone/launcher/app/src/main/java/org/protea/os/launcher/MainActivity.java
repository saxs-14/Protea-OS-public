package org.protea.os.launcher;

import android.app.Activity;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.graphics.Color;
import android.os.Bundle;
import android.view.View;
import android.widget.Button;
import android.widget.TextView;
import android.widget.LinearLayout;

import java.util.List;

public final class MainActivity extends Activity {
    private static final String PREFS = "protea_launcher";
    private static final String MODE_KEY = "mode";
    /** The same four modes, names and accents as the PC (protea-core modes.rs). */
    private static final String[] MODES = {"Desktop", "Office", "Gaming", "Dev"};
    private static final String[] ACCENTS = {"#e8735a", "#2a9d8f", "#e0218a", "#39b54a"};
    /** What each mode changes, as the PC's mode switcher previews it. */
    private static final String[] PREVIEWS = {
        "Balanced power · All notifications · Background sync on",
        "Power saving · Only important notifications · Background sync saves data",
        "Full performance · Only alarms, calls and warnings · Background sync paused",
        "Full performance · Only important notifications · Background sync on",
    };

    private TextView mode;
    private TextView preview;
    private Button undo;
    private String previousMode;
    private SharedPreferences preferences;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        preferences = getSharedPreferences(PREFS, MODE_PRIVATE);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(48, 72, 48, 48);

        TextView title = new TextView(this);
        title.setText("PROTEA");
        title.setTextSize(34);
        title.setTypeface(null, 1);

        TextView subtitle = new TextView(this);
        subtitle.setText("One identity. One system. Adaptive everywhere.");
        subtitle.setTextSize(16);

        mode = new TextView(this);
        mode.setTextSize(18);
        preview = new TextView(this);
        preview.setTextSize(14);

        LinearLayout modes = new LinearLayout(this);
        modes.setOrientation(LinearLayout.HORIZONTAL);
        for (String name : MODES) {
            Button button = new Button(this);
            button.setText(name);
            button.setOnClickListener(v -> setMode(name));
            modes.addView(button);
        }

        undo = new Button(this);
        undo.setOnClickListener(v -> {
            if (previousMode != null) {
                setMode(previousMode);
            }
        });

        TextView appsTitle = new TextView(this);
        appsTitle.setText("Applications");
        appsTitle.setTextSize(22);
        appsTitle.setPadding(0, 36, 0, 12);

        root.addView(title);
        root.addView(subtitle);
        root.addView(mode);
        root.addView(preview);
        root.addView(modes);
        root.addView(undo);
        root.addView(appsTitle);

        showMode(currentMode());
        addLaunchableApplications(root);
        setContentView(root);
    }

    private static int indexOf(String name) {
        for (int i = 0; i < MODES.length; i++) {
            if (MODES[i].equals(name)) {
                return i;
            }
        }
        return -1;
    }

    /** The saved mode; Desktop, as on the PC, when none or an unknown one is saved. */
    private String currentMode() {
        String saved = preferences.getString(MODE_KEY, MODES[0]);
        return indexOf(saved) >= 0 ? saved : MODES[0];
    }

    private void setMode(String value) {
        String current = currentMode();
        if (current.equals(value)) {
            return;
        }
        previousMode = current;
        preferences.edit().putString(MODE_KEY, value).apply();
        showMode(value);
    }

    private void showMode(String value) {
        int index = indexOf(value);
        mode.setText("Mode: " + value);
        mode.setTextColor(Color.parseColor(ACCENTS[index]));
        preview.setText(PREVIEWS[index]);
        if (previousMode == null) {
            undo.setVisibility(View.GONE);
        } else {
            undo.setText("Undo: back to " + previousMode);
            undo.setVisibility(View.VISIBLE);
        }
    }

    private void addLaunchableApplications(LinearLayout root) {
        Intent queryIntent = new Intent(Intent.ACTION_MAIN);
        queryIntent.addCategory(Intent.CATEGORY_LAUNCHER);

        PackageManager packageManager = getPackageManager();
        List<ResolveInfo> apps = packageManager.queryIntentActivities(queryIntent, 0);

        for (ResolveInfo info : apps) {
            ApplicationInfo appInfo = info.activityInfo.applicationInfo;
            String label = packageManager.getApplicationLabel(appInfo).toString();
            Button launch = new Button(this);
            launch.setText(label);
            launch.setOnClickListener(v -> {
                Intent launchIntent = packageManager.getLaunchIntentForPackage(appInfo.packageName);
                if (launchIntent != null) {
                    startActivity(launchIntent);
                }
            });
            root.addView(launch);
        }
    }
}
