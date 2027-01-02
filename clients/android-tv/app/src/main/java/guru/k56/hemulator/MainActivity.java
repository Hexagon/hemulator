package guru.k56.hemulator;

import android.app.Activity;
import android.content.res.Configuration;
import android.net.Uri;
import android.os.Bundle;
import android.view.KeyEvent;
import android.view.View;
import android.view.WindowManager;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;

import androidx.webkit.WebViewAssetLoader;

import org.json.JSONObject;

public final class MainActivity extends Activity {
    private WebView webView;
    private WebViewAssetLoader assetLoader;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        getWindow().setFlags(
                WindowManager.LayoutParams.FLAG_FULLSCREEN,
                WindowManager.LayoutParams.FLAG_FULLSCREEN
        );
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);

        webView = new WebView(this);
        webView.setBackgroundColor(0xFF15181C);
        assetLoader = new WebViewAssetLoader.Builder()
                .addPathHandler("/assets/", new WebViewAssetLoader.AssetsPathHandler(this))
                .build();
        webView.setWebViewClient(new WebViewClient() {
            @Override
            public WebResourceResponse shouldInterceptRequest(WebView view, String url) {
                return assetLoader.shouldInterceptRequest(Uri.parse(url));
            }
        });
        webView.setWebChromeClient(new WebChromeClient());

        WebSettings settings = webView.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setDatabaseEnabled(true);
        settings.setMediaPlaybackRequiresUserGesture(false);
        settings.setAllowContentAccess(true);
        settings.setSupportZoom(false);

        setContentView(webView);
        immersive();
        webView.loadUrl(appUrl());
    }

    private String appUrl() {
        String url = "https://appassets.androidplatform.net/assets/web/index.html";
        return isTv() ? url + "?androidTv=1" : url;
    }

    private boolean isTv() {
        int type = getResources().getConfiguration().uiMode & Configuration.UI_MODE_TYPE_MASK;
        return type == Configuration.UI_MODE_TYPE_TELEVISION;
    }

    private void immersive() {
        getWindow().getDecorView().setSystemUiVisibility(
                View.SYSTEM_UI_FLAG_FULLSCREEN
                        | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                        | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                        | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
        );
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        if (event.getKeyCode() == KeyEvent.KEYCODE_BACK) {
            sendKey(10009, "BrowserBack", event.getAction() == KeyEvent.ACTION_DOWN);
            return true;
        }

        int code = gamepadKey(event.getKeyCode());
        if (code != 0) {
            sendKey(code, domCode(code), event.getAction() == KeyEvent.ACTION_DOWN);
            return true;
        }

        return super.dispatchKeyEvent(event);
    }

    private static int gamepadKey(int keyCode) {
        switch (keyCode) {
            case KeyEvent.KEYCODE_BUTTON_A:
                return 0x5A; // Z
            case KeyEvent.KEYCODE_BUTTON_B:
                return 0x58; // X
            case KeyEvent.KEYCODE_BUTTON_X:
                return 0x43; // C
            case KeyEvent.KEYCODE_BUTTON_Y:
                return 0x41; // A
            case KeyEvent.KEYCODE_BUTTON_L1:
                return 0x51; // Q
            case KeyEvent.KEYCODE_BUTTON_R1:
                return 0x53; // S
            case KeyEvent.KEYCODE_BUTTON_START:
                return 13; // Enter
            case KeyEvent.KEYCODE_BUTTON_SELECT:
                return 10009; // Back
            default:
                return 0;
        }
    }

    private static String domCode(int code) {
        if (code >= 0x41 && code <= 0x5A) {
            return "Key" + (char) code;
        }
        if (code == 13) {
            return "Enter";
        }
        return "BrowserBack";
    }

    private void sendKey(int code, String domCode, boolean down) {
        if (webView == null) {
            return;
        }
        String type = down ? "keydown" : "keyup";
        String script = "(function(){"
                + "const e=new KeyboardEvent(" + JSONObject.quote(type) + ","
                + "{bubbles:true,cancelable:true,code:" + JSONObject.quote(domCode) + "});"
                + "Object.defineProperty(e,'keyCode',{value:" + code + "});"
                + "Object.defineProperty(e,'which',{value:" + code + "});"
                + "window.dispatchEvent(e);"
                + "})();";
        webView.evaluateJavascript(script, null);
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (webView != null) {
            webView.onResume();
        }
        immersive();
    }

    @Override
    protected void onPause() {
        if (webView != null) {
            webView.onPause();
        }
        super.onPause();
    }

    @Override
    protected void onDestroy() {
        if (webView != null) {
            webView.destroy();
            webView = null;
        }
        super.onDestroy();
    }
}
