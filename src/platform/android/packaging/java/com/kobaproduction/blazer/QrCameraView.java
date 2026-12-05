package com.kobaproduction.blazer;

import static android.view.ViewGroup.LayoutParams.MATCH_PARENT;
import static android.view.ViewGroup.LayoutParams.WRAP_CONTENT;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Typeface;
import android.os.Build;
import android.view.Gravity;
import android.view.SurfaceView;
import android.view.View;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

/** Full-window camera controls and an aspect-ratio-preserving preview. */
final class QrCameraView extends LinearLayout {
    private final FrameLayout viewport;
    private final SurfaceView preview;
    private final View guide;
    private int frameWidth;
    private int frameHeight;

    QrCameraView(Context context, String title, String hint, String cancel, Runnable dismiss) {
        super(context);
        setOrientation(VERTICAL);
        setBackgroundResource(R.color.background);
        addView(header(title, hint));

        viewport = new FrameLayout(context);
        viewport.setBackgroundColor(Color.BLACK);
        preview = new SurfaceView(context);
        guide = new Guide(context);
        viewport.addView(preview, new FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT, Gravity.CENTER));
        viewport.addView(guide, new FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT, Gravity.CENTER));
        viewport.addOnLayoutChangeListener((view, left, top, right, bottom, oldLeft, oldTop,
                oldRight, oldBottom) -> fitPreview(right - left, bottom - top));
        addView(viewport, new LayoutParams(MATCH_PARENT, 0, 1));
        addView(footer(cancel, dismiss));
    }

    private View header(String title, String hint) {
        LinearLayout row = paddedColumn();
        TextView heading = new TextView(getContext());
        heading.setText(title);
        heading.setTextColor(getContext().getColor(R.color.foreground));
        heading.setTextSize(20);
        heading.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        if (Build.VERSION.SDK_INT >= 28) heading.setAccessibilityHeading(true);
        row.addView(heading);
        TextView caption = new TextView(getContext());
        caption.setText(hint);
        caption.setTextColor(getContext().getColor(R.color.muted));
        caption.setTextSize(14);
        caption.setPadding(0, dp(4), 0, 0);
        row.addView(caption);
        return row;
    }

    private View footer(String label, Runnable dismiss) {
        LinearLayout row = paddedColumn();
        Button cancel = new Button(getContext());
        cancel.setText(label);
        cancel.setAllCaps(false);
        cancel.setMinHeight(dp(48));
        cancel.setOnClickListener(v -> dismiss.run());
        row.addView(cancel, new LayoutParams(MATCH_PARENT, WRAP_CONTENT));
        return row;
    }

    private LinearLayout paddedColumn() {
        LinearLayout column = new LinearLayout(getContext());
        column.setOrientation(VERTICAL);
        column.setPadding(dp(18), dp(10), dp(18), dp(10));
        return column;
    }

    SurfaceView preview() {
        return preview;
    }

    void setPreviewSize(int width, int height) {
        frameWidth = width;
        frameHeight = height;
        fitPreview(viewport.getWidth(), viewport.getHeight());
    }

    private void fitPreview(int width, int height) {
        if (frameWidth == 0 || frameHeight == 0 || width == 0 || height == 0) return;
        float scale = Math.min((float) width / frameWidth, (float) height / frameHeight);
        int fittedWidth = Math.max(1, Math.round(frameWidth * scale));
        int fittedHeight = Math.max(1, Math.round(frameHeight * scale));
        FrameLayout.LayoutParams size = (FrameLayout.LayoutParams) preview.getLayoutParams();
        if (size.width == fittedWidth && size.height == fittedHeight) return;
        preview.setLayoutParams(new FrameLayout.LayoutParams(fittedWidth, fittedHeight, Gravity.CENTER));
        guide.setLayoutParams(new FrameLayout.LayoutParams(fittedWidth, fittedHeight, Gravity.CENTER));
    }

    private int dp(float size) {
        return Math.round(size * getResources().getDisplayMetrics().density);
    }

    private final class Guide extends View {
        private final Paint stroke = new Paint(Paint.ANTI_ALIAS_FLAG);

        Guide(Context context) {
            super(context);
            stroke.setColor(context.getColor(R.color.accent));
            stroke.setStrokeWidth(dp(3));
            stroke.setStrokeCap(Paint.Cap.ROUND);
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        }

        @Override protected void onDraw(Canvas canvas) {
            float size = Math.min(dp(300), Math.min(getWidth(), getHeight()) * 0.66f);
            float x = (getWidth() - size) / 2;
            float y = (getHeight() - size) / 2;
            float arm = Math.min(dp(26), size / 4);
            corner(canvas, x, y, arm, arm);
            corner(canvas, x + size, y, -arm, arm);
            corner(canvas, x, y + size, arm, -arm);
            corner(canvas, x + size, y + size, -arm, -arm);
        }

        private void corner(Canvas canvas, float x, float y, float dx, float dy) {
            canvas.drawLine(x, y, x + dx, y, stroke);
            canvas.drawLine(x, y, x, y + dy, stroke);
        }
    }
}
