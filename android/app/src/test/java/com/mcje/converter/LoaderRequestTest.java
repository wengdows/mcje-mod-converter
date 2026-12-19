package com.mcje.converter;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class LoaderRequestTest {

    @Test
    public void switchingVersionRejectsPreviousResponse() {
        assertFalse(MainActivity.isCurrentLoaderRequest(1, 2, "26.3", "26.4"));
        assertFalse(MainActivity.isCurrentLoaderRequest(2, 2, "26.3", "26.4"));
        assertTrue(MainActivity.isCurrentLoaderRequest(2, 2, "26.4", "26.4"));
    }

    @Test
    public void abaSwitchRejectsEarlierRequestForSameVersion() {
        assertFalse(MainActivity.isCurrentLoaderRequest(1, 3, "26.4", "26.4"));
        assertFalse(MainActivity.isCurrentLoaderRequest(2, 3, "26.3", "26.4"));
        assertTrue(MainActivity.isCurrentLoaderRequest(3, 3, "26.4", "26.4"));
    }

    @Test
    public void responseRequiresSelectedVersion() {
        assertFalse(MainActivity.isCurrentLoaderRequest(1, 1, "26.4", null));
    }
}
