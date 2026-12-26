package io.github.fitudao3788.krkrz;

import android.os.Build;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.WindowInsets;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;

/** 届いた操作をためて、ネイティブ側に 1 つずつ渡す。種類と中身をタブで区切る。 */
final class Inputs {
    private final LinkedBlockingQueue<String> queue = new LinkedBlockingQueue<>();
    private int covered;

    String next(String wait) {
        try {
            String input = wait.isEmpty()
                    ? queue.take()
                    : queue.poll(Long.parseLong(wait), TimeUnit.MILLISECONDS);
            return input == null ? "" : input;
        } catch (InterruptedException error) {
            return null;
        }
    }

    void add(String kind, Object... content) {
        StringBuilder input = new StringBuilder(kind);
        if (content.length == 0) {
            input.append('\t');
        }
        for (Object part : content) {
            input.append('\t').append(part);
        }
        queue.add(input.toString());
    }

    void touch(MotionEvent event) {
        String phase;
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
            case MotionEvent.ACTION_POINTER_DOWN:
                phase = "down";
                break;
            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_POINTER_UP:
                phase = "up";
                break;
            case MotionEvent.ACTION_MOVE:
                phase = "move";
                break;
            case MotionEvent.ACTION_CANCEL:
                phase = "cancel";
                break;
            default:
                return;
        }
        boolean isAll = phase.equals("move") || phase.equals("cancel");
        for (int index = 0; index < event.getPointerCount(); index++) {
            if (isAll || index == event.getActionIndex()) {
                add("touch", event.getPointerId(index), phase, event.getX(index), event.getY(index));
            }
        }
    }

    /** スティックと、軸として届く十字キー。 */
    boolean tilt(MotionEvent event) {
        if (!event.isFromSource(InputDevice.SOURCE_JOYSTICK)
                || event.getActionMasked() != MotionEvent.ACTION_MOVE) {
            return false;
        }
        float across = larger(event, MotionEvent.AXIS_X, MotionEvent.AXIS_HAT_X);
        float along = larger(event, MotionEvent.AXIS_Y, MotionEvent.AXIS_HAT_Y);
        add("tilt", across, -along);
        return true;
    }

    private static float larger(MotionEvent event, int stick, int hat) {
        float tilt = event.getAxisValue(stick);
        float pressed = event.getAxisValue(hat);
        return Math.abs(pressed) > Math.abs(tilt) ? pressed : tilt;
    }

    /** 音量など、OS の使うキーは受け取らない。 */
    boolean key(KeyEvent event) {
        int code = event.getKeyCode();
        boolean isDown = event.getAction() == KeyEvent.ACTION_DOWN;
        if (code == KeyEvent.KEYCODE_BACK) {
            if (isDown && event.getRepeatCount() == 0) {
                add("back");
            }
            return true;
        }
        boolean isDirection = code >= KeyEvent.KEYCODE_DPAD_UP && code <= KeyEvent.KEYCODE_DPAD_RIGHT;
        boolean isFromPad = event.isFromSource(InputDevice.SOURCE_GAMEPAD)
                || event.isFromSource(InputDevice.SOURCE_JOYSTICK);
        if (KeyEvent.isGamepadButton(code) || (isDirection && isFromPad)) {
            add("pad", code, isDown);
            return true;
        }
        if (event.isSystem()) {
            return false;
        }
        if (isDown) {
            int letter = event.getUnicodeChar();
            boolean isText = letter >= ' ';
            add("press", code, event.getRepeatCount() > 0, isText ? new String(Character.toChars(letter)) : "");
        } else if (event.getAction() == KeyEvent.ACTION_UP) {
            add("release", code);
        }
        return true;
    }

    void releaseAll() {
        add("release_all");
    }

    /** 画面のキーボードの高さを伝える。 */
    @SuppressWarnings("deprecation")
    void cover(WindowInsets insets) {
        int height = Build.VERSION.SDK_INT >= 30
                ? insets.getInsets(WindowInsets.Type.ime()).bottom
                : insets.getSystemWindowInsetBottom();
        if (height != covered) {
            covered = height;
            add("cover", height);
        }
    }
}
