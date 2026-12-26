package io.github.fitudao3788.krkrz;

import android.content.Context;
import android.text.InputType;
import android.view.KeyEvent;
import android.view.View;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;

/** 画面のキーボードから文字を受け取る、見えない部品。入力欄は、ゲームの画面に描かれている。 */
final class TextReceiver extends View {
    private final Inputs inputs;
    private boolean isUsed;

    TextReceiver(Context context, Inputs inputs) {
        super(context);
        this.inputs = inputs;
        setFocusable(true);
        setFocusableInTouchMode(true);
    }

    void use(boolean isUsed) {
        InputMethodManager keyboard = getContext().getSystemService(InputMethodManager.class);
        boolean isStarting = isUsed && !this.isUsed;
        this.isUsed = isUsed;
        if (isUsed) {
            requestFocus();
            if (isStarting) {
                keyboard.restartInput(this);
            }
            keyboard.showSoftInput(this, 0);
        } else {
            keyboard.hideSoftInputFromWindow(getWindowToken(), 0);
        }
    }

    @Override
    public boolean onCheckIsTextEditor() {
        return isUsed;
    }

    @Override
    public InputConnection onCreateInputConnection(EditorInfo info) {
        if (!isUsed) {
            return null;
        }
        info.inputType = InputType.TYPE_CLASS_TEXT;
        info.imeOptions = EditorInfo.IME_ACTION_DONE
                | EditorInfo.IME_FLAG_NO_EXTRACT_UI
                | EditorInfo.IME_FLAG_NO_FULLSCREEN;
        return new Connection();
    }

    private final class Connection extends BaseInputConnection {
        /** 変換中の文字。 */
        private String composing = "";

        Connection() {
            super(TextReceiver.this, false);
        }

        @Override
        public boolean setComposingText(CharSequence text, int position) {
            composing = text.toString();
            inputs.add("compose", composing);
            return true;
        }

        @Override
        public boolean commitText(CharSequence text, int position) {
            composing = "";
            inputs.add("text", text);
            return true;
        }

        @Override
        public boolean finishComposingText() {
            if (!composing.isEmpty()) {
                commitText(composing, 1);
            }
            return true;
        }

        @Override
        public boolean deleteSurroundingText(int before, int after) {
            press(KeyEvent.KEYCODE_DEL, before);
            press(KeyEvent.KEYCODE_FORWARD_DEL, after);
            return true;
        }

        @Override
        public boolean performEditorAction(int action) {
            finishComposingText();
            press(KeyEvent.KEYCODE_ENTER, 1);
            return true;
        }

        @Override
        public boolean sendKeyEvent(KeyEvent event) {
            return inputs.key(event);
        }

        private void press(int code, int count) {
            for (int index = 0; index < count; index++) {
                inputs.key(new KeyEvent(KeyEvent.ACTION_DOWN, code));
                inputs.key(new KeyEvent(KeyEvent.ACTION_UP, code));
            }
        }
    }
}
