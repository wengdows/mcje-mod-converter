package com.mcje.converter;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class ProvidersTest {
    @Test
    public void keylessDownloadUsesMcimirrorWithoutChangingFilePath() {
        assertEquals(
                "https://mod.mcimirror.top/files/9882/487/jei.jar",
                Providers.mirrorDownloadUrl(
                        "https://edge.forgecdn.net/files/9882/487/jei.jar"));
    }

    @Test
    public void mirrorDownloadKeepsOtherHostsUnchanged() {
        String media = "https://mediafilez.forgecdn.net/files/9882/487/jei.jar";
        String lookalike = "https://edge.forgecdn.net.example.invalid/files/jei.jar";
        assertEquals(media, Providers.mirrorDownloadUrl(media));
        assertEquals(lookalike, Providers.mirrorDownloadUrl(lookalike));
    }

    @Test
    public void projectMatchingAcceptsLoaderSuffixAndQualifiedTitle() {
        assertTrue(Providers.projectMatches("ftblibrary", "ftblibrary",
                "ftb-library-fabric", "FTB Library (Fabric)"));
        assertTrue(Providers.projectMatches("ftbultimine", "ftbultimine",
                "ftb-ultimine-fabric", "FTB Ultimine (Fabric)"));
        assertFalse(Providers.projectMatches("ftblibrary", "ftblibrary",
                "parker-ultimate-ftb-ultimine-port", "Parker FTB Ultimine (Fabric/Forge/NeoForge)"));
    }
}
