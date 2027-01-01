package org.spoke.mail

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.unit.dp

/** Mail actions missing from the core icon set. Material Icons by Google, Apache License 2.0. */
internal object Symbols {
    private fun icon(name: String, path: String, mirror: Boolean = false): Lazy<ImageVector> = lazy {
        ImageVector.Builder(name, 24.dp, 24.dp, 24f, 24f, autoMirror = mirror)
            .addPath(PathParser().parsePathString(path).toNodes(), fill = SolidColor(Color.Black)).build()
    }
    val Archive by icon("Archive", "M20.54,5.23l-1.39,-1.68C18.88,3.21 18.47,3 18,3H6c-0.47,0 -0.88,0.21 -1.16,0.55L3.46,5.23C3.17,5.57 3,6.02 3,6.5V19c0,1.1 0.9,2 2,2h14c1.1,0 2,-0.9 2,-2V6.5c0,-0.48 -0.17,-0.93 -0.46,-1.27zM6.24,5h11.52l0.83,1H5.42l0.82,-1zM5,19V8h14v11H5zM13.45,10h-2.9v3H8l4,4 4,-4h-2.55z")
    val MoveToInbox by icon("MoveToInbox", "M19,3H5c-1.1,0 -2,0.9 -2,2v14c0,1.1 0.9,2 2,2h14c1.1,0 2,-0.9 2,-2V5c0,-1.1 -0.9,-2 -2,-2zM19,15h-4c0,1.66 -1.34,3 -3,3s-3,-1.34 -3,-3H5V5h14v10zM16,10h-3V7h-2v3H8l4,4 4,-4z")
    val Read by icon("Read", "M21.99,8c0,-0.72 -0.37,-1.35 -0.94,-1.7L12,1 2.95,6.3C2.38,6.65 2,7.28 2,8v10c0,1.1 0.9,2 2,2h16c1.1,0 2,-0.9 2,-2l-0.01,-10zM19.99,8v0.01L12,13 4,8l8,-4.68L19.99,8zM4,18v-7.66l8,5.02 7.99,-4.99L20,18H4z")
    val Snooze by icon("Snooze", "M11.99,2C6.47,2 2,6.48 2,12s4.47,10 9.99,10C17.52,22 22,17.52 22,12S17.52,2 11.99,2zM12,20c-4.42,0 -8,-3.58 -8,-8s3.58,-8 8,-8 8,3.58 8,8 -3.58,8 -8,8zM12.5,7H11v6l5.25,3.15 0.75,-1.23 -4.5,-2.67z")
    val Attach by icon("Attach", "M16.5,6v11.5c0,2.21 -1.79,4 -4,4s-4,-1.79 -4,-4V5c0,-1.38 1.12,-2.5 2.5,-2.5s2.5,1.12 2.5,2.5v10.5c0,0.55 -0.45,1 -1,1s-1,-0.45 -1,-1V6H10v9.5c0,1.38 1.12,2.5 2.5,2.5s2.5,-1.12 2.5,-2.5V5c0,-2.21 -1.79,-4 -4,-4S7,2.79 7,5v12.5c0,3.04 2.46,5.5 5.5,5.5s5.5,-2.46 5.5,-5.5V6h-1.5z")
    val Reply by icon("Reply", "M10,9V5l-7,7 7,7v-4.1c5,0 8.5,1.6 11,5.1 -1,-5 -4,-10 -11,-11z", mirror = true)
    val Latest by icon("Latest", "M12,12.5l-6,-6l1.5,-1.5L12,9.5L16.5,5L18,6.5zM12,19l-6,-6l1.5,-1.5L12,16l4.5,-4.5L18,13z")
    val Earlier by icon("Earlier", "M12,11.5l-6,6l1.5,1.5L12,14.5L16.5,19L18,17.5zM12,5l-6,6l1.5,1.5L12,8l4.5,4.5L18,11z")
    val Filter by icon("Filter", "M10,18h4v-2h-4v2zM3,6v2h18V6H3zM6,13h12v-2H6v2z")
}
