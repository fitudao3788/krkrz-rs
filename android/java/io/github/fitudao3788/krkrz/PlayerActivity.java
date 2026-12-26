package io.github.fitudao3788.krkrz;

import android.app.Activity;
import android.app.AlertDialog;
import android.app.NativeActivity;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.DocumentsContract;
import android.util.Log;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import java.io.IOException;
import java.util.concurrent.LinkedBlockingQueue;

/**
 * プレイヤーの画面。
 *
 * <p>文字列を 2 つ受け取るメソッドは、ネイティブ側のゲームのスレッドから呼ばれる。うまくいかなければ null を返す。
 */
public class PlayerActivity extends NativeActivity {
    private static final String TAG = "krkrz-rs";
    private static final int CHOOSE_FOLDER = 1;
    private static final int CHOOSE_FILE = 2;

    /** ダイアログへの返事。選ばずに閉じたときは空。 */
    private final LinkedBlockingQueue<String> answers = new LinkedBlockingQueue<>();

    private final Inputs inputs = new Inputs();
    private ChosenFiles files;
    private Documents documents;
    private TextReceiver textReceiver;

    @Override
    protected void onCreate(Bundle state) {
        WindowManager.LayoutParams look = getWindow().getAttributes();
        if (Build.VERSION.SDK_INT >= 28) {
            look.layoutInDisplayCutoutMode =
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
        }
        getWindow().setAttributes(look);
        // 自動で読み進めている間も、画面を消さない。
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        super.onCreate(state);
        // ネイティブ側に直接届く形では、スティックと文字の入力を扱えない。
        getWindow().takeInputQueue(null);
        files = new ChosenFiles(this);
        documents = new Documents(getContentResolver());
        textReceiver = new TextReceiver(this, inputs);
        addContentView(textReceiver, new ViewGroup.LayoutParams(1, 1));
        if (Build.VERSION.SDK_INT >= 30) {
            getWindow().setDecorFitsSystemWindows(false);
        }
        getWindow().getDecorView().setOnApplyWindowInsetsListener((view, insets) -> {
            inputs.cover(insets);
            return view.onApplyWindowInsets(insets);
        });
    }

    @Override
    public void onWindowFocusChanged(boolean isFocused) {
        super.onWindowFocusChanged(isFocused);
        if (isFocused) {
            hideBars(getWindow());
        } else {
            inputs.releaseAll();
        }
    }

    @Override
    public boolean dispatchTouchEvent(MotionEvent event) {
        inputs.touch(event);
        return true;
    }

    @Override
    public boolean dispatchGenericMotionEvent(MotionEvent event) {
        return inputs.tilt(event) || super.dispatchGenericMotionEvent(event);
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        return inputs.key(event) || super.dispatchKeyEvent(event);
    }

    /** 次の操作を待つ。`wait` (ミリ秒) の間に何もなければ空。 */
    @SuppressWarnings("unused")
    String nextInput(String wait, String nothing) {
        return inputs.next(wait);
    }

    @SuppressWarnings("unused")
    String useKeyboard(String show, String nothing) {
        runOnUiThread(() -> textReceiver.use(!show.isEmpty()));
        return "";
    }

    @SuppressWarnings("deprecation")
    private static void hideBars(Window window) {
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController bars = window.getInsetsController();
            bars.setSystemBarsBehavior(
                    WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
            bars.hide(WindowInsets.Type.systemBars());
        } else {
            window.getDecorView().setSystemUiVisibility(
                    View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                            | View.SYSTEM_UI_FLAG_FULLSCREEN
                            | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                            | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                            | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                            | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
        }
    }

    /** `show` を画面のスレッドで行い、`answers` に返事が届くまで待つ。 */
    private String askOnScreen(Runnable show) {
        answers.clear();
        runOnUiThread(() -> {
            try {
                show.run();
            } catch (RuntimeException error) {
                Log.w(TAG, error);
                answers.add("");
            }
        });
        try {
            return answers.take();
        } catch (InterruptedException error) {
            return "";
        }
    }

    /** 「戻る」では閉じるが、外側に触れただけでは閉じない。 */
    private static void show(AlertDialog.Builder dialog) {
        dialog.show().setCanceledOnTouchOutside(false);
    }

    private AlertDialog.Builder dialog(String title) {
        return new AlertDialog.Builder(this, android.R.style.Theme_DeviceDefault_Dialog_Alert)
                .setTitle(title)
                .setOnCancelListener(closed -> answers.add(""));
    }

    /** ゲームの一覧を見せて選ばせる。引数と返事は {@link GameList#show}。 */
    @SuppressWarnings("unused")
    String chooseGame(String rows, String nothing) {
        String answer = askOnScreen(() -> hideBars(GameList.show(this, rows, answers::add)));
        return answer.isEmpty() ? null : answer;
    }

    /** 知らせを見せ、閉じるまで待つ。 */
    @SuppressWarnings("unused")
    String inform(String text, String caption) {
        askOnScreen(() -> show(dialog(caption).setMessage(text)
                .setPositiveButton("OK", (shown, index) -> answers.add("ok"))));
        return "";
    }

    @SuppressWarnings("unused")
    String confirm(String text, String caption) {
        String answer = askOnScreen(() -> show(dialog(caption).setMessage(text)
                .setPositiveButton("はい", (shown, index) -> answers.add("yes"))
                .setNegativeButton("いいえ", (shown, index) -> answers.add("no"))));
        return answer.equals("yes") ? answer : null;
    }

    /** 画面を閉じ、最近使ったアプリの一覧からも外す。すぐあとにプロセスが終わるので、ここで済ませる。 */
    @SuppressWarnings("unused")
    String close(String none, String nothing) {
        files.sendBack();
        finishAndRemoveTask();
        return "";
    }

    @SuppressWarnings("unused")
    String openUrl(String url, String nothing) {
        try {
            startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url))
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            return url;
        } catch (ActivityNotFoundException error) {
            return failed(error);
        }
    }

    @SuppressWarnings("unused")
    String clipboardText(String none, String nothing) {
        ClipData content = getSystemService(ClipboardManager.class).getPrimaryClip();
        return content == null || content.getItemCount() == 0
                ? null
                : String.valueOf(content.getItemAt(0).coerceToText(this));
    }

    @SuppressWarnings("unused")
    String setClipboardText(String text, String nothing) {
        getSystemService(ClipboardManager.class).setPrimaryClip(ClipData.newPlainText(TAG, text));
        return "";
    }

    /** フォルダーを選ばせる。選んだフォルダーは、次に起動したときも読める。 */
    @SuppressWarnings("unused")
    String chooseFolder(String none, String nothing) {
        String answer = askOnScreen(() -> startActivityForResult(
                new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)
                        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION
                                | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION),
                CHOOSE_FOLDER));
        return answer.isEmpty() ? null : answer;
    }

    private Uri chooseDocument(Intent intent) {
        String answer = askOnScreen(() -> startActivityForResult(
                intent.addCategory(Intent.CATEGORY_OPENABLE), CHOOSE_FILE));
        return answer.isEmpty() ? null : Uri.parse(answer);
    }

    /** 読むファイルを選ばせ、パスで読める写しの場所を返す。 */
    @SuppressWarnings("unused")
    String chooseFile(String name, String nothing) {
        Uri file = chooseDocument(new Intent(Intent.ACTION_OPEN_DOCUMENT).setType("*/*"));
        try {
            return file == null ? null : files.copyIn(file, documents.nameOf(file.toString()));
        } catch (IOException | RuntimeException error) {
            return failed(error);
        }
    }

    /** 書くファイルを選ばせ、代わりに書いてもらう場所を返す。書いたものは選んだファイルに移す。 */
    @SuppressWarnings("unused")
    String saveFile(String name, String nothing) {
        Uri file = chooseDocument(new Intent(Intent.ACTION_CREATE_DOCUMENT)
                .setType("application/octet-stream")
                .putExtra(Intent.EXTRA_TITLE, name));
        try {
            return file == null ? null : files.prepareToSave(file, documents.nameOf(file.toString()));
        } catch (IOException | RuntimeException error) {
            return failed(error);
        }
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        if (request != CHOOSE_FOLDER && request != CHOOSE_FILE) {
            super.onActivityResult(request, result, data);
            return;
        }
        Uri tree = result == Activity.RESULT_OK && data != null ? data.getData() : null;
        if (tree == null || request == CHOOSE_FILE) {
            answers.add(tree == null ? "" : tree.toString());
            return;
        }
        try {
            getContentResolver().takePersistableUriPermission(
                    tree, Intent.FLAG_GRANT_READ_URI_PERMISSION);
        } catch (SecurityException error) {
            // 今回だけは読める。
            Log.w(TAG, error);
        }
        String id = DocumentsContract.getTreeDocumentId(tree);
        answers.add(DocumentsContract.buildDocumentUriUsingTree(tree, id).toString());
    }

    @SuppressWarnings("unused")
    String listFolder(String folder, String nothing) {
        return documents.list(folder);
    }

    @SuppressWarnings("unused")
    String nameOf(String address, String nothing) {
        return documents.nameOf(address);
    }

    @SuppressWarnings("unused")
    String openFile(String file, String nothing) {
        return documents.open(file);
    }

    private static String failed(Exception error) {
        Log.w(TAG, error);
        return null;
    }
}
