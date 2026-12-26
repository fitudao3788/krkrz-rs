package io.github.fitudao3788.krkrz;

import android.app.Activity;
import android.app.Dialog;
import android.content.res.ColorStateList;
import android.graphics.Color;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.os.Build;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;
import android.widget.LinearLayout;
import android.widget.PopupMenu;
import android.widget.ScrollView;
import android.widget.TextView;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;
import java.util.function.Consumer;

/** 指で操作するゲームの一覧。画面全体を覆う。 */
final class GameList {
    private static final int BACKGROUND = Color.rgb(27, 27, 27);
    private static final int ROW = Color.rgb(60, 60, 60);
    private static final int PRESSED = Color.rgb(100, 100, 100);
    private static final int TEXT = Color.rgb(230, 230, 230);
    private static final int FAINT = Color.rgb(165, 165, 165);
    private static final int MARGIN = 20;
    private static final int MOST_WIDTH = 760;

    private final Activity activity;
    private final Consumer<String> answer;
    private final Dialog dialog;

    private GameList(Activity activity, Consumer<String> answer) {
        this.activity = activity;
        this.answer = answer;
        dialog = new Dialog(activity, android.R.style.Theme_DeviceDefault_NoActionBar_Fullscreen);
    }

    /**
     * 一覧を見せる。
     *
     * @param rows 1 行に 1 つのゲーム。最後に遊んだ時刻 (秒、まだなら 0)、フォルダーを読めれば 1、名前の順。
     * @param answer `add`、`play 番号`、`forget 番号` のどれかを受け取る。戻るで閉じたときは空。
     * @return 表示した窓。
     */
    static Window show(Activity activity, String rows, Consumer<String> answer) {
        GameList list = new GameList(activity, answer);
        list.dialog.setContentView(list.page(rows));
        list.dialog.setOnCancelListener(closed -> answer.accept(""));
        Window window = list.dialog.getWindow();
        window.setLayout(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
        if (Build.VERSION.SDK_INT >= 28) {
            WindowManager.LayoutParams look = window.getAttributes();
            look.layoutInDisplayCutoutMode =
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            window.setAttributes(look);
        }
        list.dialog.show();
        return window;
    }

    private View page(String rows) {
        LinearLayout column = new LinearLayout(activity);
        column.setOrientation(LinearLayout.VERTICAL);
        column.setPadding(0, pixels(MARGIN), 0, pixels(MARGIN));
        column.addView(text("ゲーム一覧", 22, TEXT), below(8));

        String[] games = rows.isEmpty() ? new String[0] : rows.split("\n");
        for (int index = 0; index < games.length; index++) {
            column.addView(row(index, games[index].split("\t", 3)), below(6));
        }
        if (games.length == 0) {
            TextView guide =
                    text("「ゲームを追加」から、data.xp3 などがあるフォルダーを選んでください。", 15, TEXT);
            guide.setGravity(Gravity.CENTER);
            guide.setPadding(0, pixels(24), 0, pixels(24));
            column.addView(guide, below(0));
        }
        TextView add = text("＋ ゲームを追加", 16, TEXT);
        add.setGravity(Gravity.CENTER);
        add.setMinHeight(pixels(52));
        press(add, () -> choose("add"));
        column.addView(add, below(0));

        // 横に長い画面では、中央の読みやすい幅にまとめる。
        int screen = activity.getResources().getDisplayMetrics().widthPixels;
        int width = Math.min(screen - 2 * pixels(MARGIN), pixels(MOST_WIDTH));
        ScrollView scroll = new ScrollView(activity);
        scroll.setBackgroundColor(BACKGROUND);
        scroll.addView(
                column,
                new ScrollView.LayoutParams(
                        width, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.CENTER_HORIZONTAL));
        return scroll;
    }

    /** 1 つのゲーム。触れると始め、長押しか「…」でほかの操作を見せる。 */
    private View row(int index, String[] game) {
        boolean isPresent = game[1].equals("1");
        LinearLayout row = new LinearLayout(activity);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setMinimumHeight(pixels(68));
        row.setPadding(pixels(16), pixels(9), pixels(8), pixels(9));

        LinearLayout names = new LinearLayout(activity);
        names.setOrientation(LinearLayout.VERTICAL);
        TextView title = text(game[2], 18, isPresent ? TEXT : FAINT);
        title.setSingleLine();
        title.setEllipsize(TextUtils.TruncateAt.END);
        names.addView(title);
        names.addView(text(note(game[0], isPresent), 13, FAINT));
        row.addView(
                names,
                new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));

        TextView more = text("…", 20, TEXT);
        more.setGravity(Gravity.CENTER);
        press(more, () -> others(more, index));
        row.addView(more, new LinearLayout.LayoutParams(pixels(44), pixels(44)));

        press(row, () -> {
            if (isPresent) {
                choose("play " + index);
            }
        });
        row.setOnLongClickListener(held -> {
            others(more, index);
            return true;
        });
        return row;
    }

    private static String note(String played, boolean isPresent) {
        if (!isPresent) {
            return "フォルダーが見つかりません";
        }
        long seconds = Long.parseLong(played);
        return seconds == 0
                ? "まだ遊んでいません"
                : "最後に遊んだ日 "
                        + new SimpleDateFormat("yyyy/MM/dd", Locale.JAPAN)
                                .format(new Date(seconds * 1000));
    }

    private void others(View anchor, int index) {
        PopupMenu menu = new PopupMenu(activity, anchor);
        menu.getMenu().add("一覧から外す (ファイルは消えません)");
        menu.setOnMenuItemClickListener(item -> {
            choose("forget " + index);
            return true;
        });
        menu.show();
    }

    private void choose(String chosen) {
        dialog.dismiss();
        answer.accept(chosen);
    }

    private TextView text(String words, int size, int color) {
        TextView view = new TextView(activity);
        view.setText(words);
        view.setTextSize(size);
        view.setTextColor(color);
        return view;
    }

    /** 角の丸いボタンの見た目にして、触れたときの処理を付ける。 */
    private void press(View view, Runnable action) {
        GradientDrawable shape = new GradientDrawable();
        shape.setColor(ROW);
        shape.setCornerRadius(pixels(6));
        view.setBackground(new RippleDrawable(ColorStateList.valueOf(PRESSED), shape, null));
        view.setOnClickListener(touched -> action.run());
    }

    private LinearLayout.LayoutParams below(int space) {
        LinearLayout.LayoutParams place = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        place.bottomMargin = pixels(space);
        return place;
    }

    private int pixels(int units) {
        return Math.round(units * activity.getResources().getDisplayMetrics().density);
    }
}
