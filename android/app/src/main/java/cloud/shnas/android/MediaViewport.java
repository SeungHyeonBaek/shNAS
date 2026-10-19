package cloud.shnas.android;

/** Android insets are physical pixels; CSS lengths use density-independent pixels. */
final class MediaViewport {
    private MediaViewport() { }
    static double cssPixels(int physicalPixels, float density) {
        if (!Float.isFinite(density) || density <= 0) density = 1;
        return Math.round(Math.max(0, physicalPixels) / (double) density * 100.0) / 100.0;
    }
}
