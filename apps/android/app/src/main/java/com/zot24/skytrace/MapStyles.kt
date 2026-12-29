package com.zot24.skytrace

import org.maplibre.android.maps.Style
import org.maplibre.android.style.layers.HillshadeLayer
import org.maplibre.android.style.layers.PropertyFactory
import org.maplibre.android.style.layers.SymbolLayer
import org.maplibre.android.style.sources.RasterDemSource
import org.maplibre.android.style.sources.TileSet

/**
 * Satellite is EOxCloudless (CC BY-NC-SA 4.0, non-commercial); see the README licence note.
 *
 * [url] is where the style's document is fetched from, null for the one in the app's assets. [file] is its name there,
 * and on the phone once fetched: see [StyleDocs]. [ground] is the style's own background colour.
 */
enum class MapStyle(val label: String, val credit: String, val url: String?, val file: String, val ground: String) {
    DARK("Dark", "© OpenFreeMap · © OpenStreetMap contributors", "https://tiles.openfreemap.org/styles/dark", "dark.json", "rgb(12,12,12)"),
    SATELLITE("Satellite", EOX_ATTRIBUTION, null, "satellite.json", "#05070a"),
    TERRAIN(
        "Terrain",
        "© OpenFreeMap · © OpenStreetMap contributors · Elevation: Mapzen Terrain Tiles on AWS Open Data (SRTM, GMTED2010, ETOPO1, NED and others)",
        "https://tiles.openfreemap.org/styles/liberty",
        "liberty.json",
        "#f8f4f0",
    ),
}

fun addTerrain(style: Style) {
    val tiles = TileSet("2.2.0", "https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{z}/{x}/{y}.png")
    tiles.encoding = "terrarium"
    tiles.maxZoom = 15f
    style.addSource(RasterDemSource("dem", tiles, 256))
    val shade = HillshadeLayer("hillshade", "dem").withProperties(
        PropertyFactory.hillshadeExaggeration(0.55f),
        PropertyFactory.hillshadeShadowColor("#473b2a"),
        PropertyFactory.hillshadeHighlightColor("#ffffff"),
    )
    val below = style.layers.firstOrNull { it.id == "water" }?.id
        ?: style.layers.firstOrNull { it is SymbolLayer }?.id
    if (below != null) style.addLayerBelow(shade, below) else style.addLayer(shade)
}

/** Verbatim from cloudless.eox.at/license-non-commercial; it must stay fully visible while the imagery shows. */
const val EOX_ATTRIBUTION = "EOxCloudless https://cloudless.eox.at by EOX IT Services GmbH (Contains modified Copernicus Sentinel data 2025)"

