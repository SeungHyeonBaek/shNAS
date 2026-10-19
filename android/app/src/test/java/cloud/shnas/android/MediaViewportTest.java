package cloud.shnas.android;
import org.junit.Test;
import static org.junit.Assert.*;
public class MediaViewportTest {
 @Test public void physicalInsetsBecomeCssPixels(){assertEquals(24,MediaViewport.cssPixels(72,3),.001);assertEquals(24,MediaViewport.cssPixels(48,2),.001);}
 @Test public void fullscreenCanClearInsets(){assertEquals(0,MediaViewport.cssPixels(0,3),0);assertEquals(0,MediaViewport.cssPixels(-40,3),0);}
 @Test public void invalidDensityCannotCreateInvalidCss(){assertEquals(48,MediaViewport.cssPixels(48,Float.NaN),0);assertEquals(48,MediaViewport.cssPixels(48,0),0);assertEquals(48,MediaViewport.cssPixels(48,Float.POSITIVE_INFINITY),0);}
 @Test public void fractionalDensityIsNotRoundedToWholePixels(){assertEquals(21.33,MediaViewport.cssPixels(64,3),.001);}
}
