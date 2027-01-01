package com.episodist

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp

// The pieces of the screens, as Android's own apps (and Cast Relay's) have them.

/** A section's rows, each on its own tile (as Android 16's settings have them): the group's
 * outer corners round, its inner ones small, a thin gap between. */
class GroupScope {
    val rows = mutableListOf<Pair<Boolean, @Composable () -> Unit>>()
    /** A row; `selected`: its tile in the selected colour (a season chosen, with what goes with it). */
    fun row(selected: Boolean = false, content: @Composable () -> Unit) {
        rows += selected to content
    }
}

/** A section: its heading, its rows as tiles. */
@Composable
fun Group(title: String?, build: GroupScope.() -> Unit) {
    title?.let { Section(it) }
    val rows = GroupScope().apply(build).rows
    Column(Modifier.padding(horizontal = 16.dp).fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        rows.forEachIndexed { i, (selected, row) ->
            val big = 24.dp
            val small = 4.dp
            val shape = RoundedCornerShape(
                topStart = if (i == 0) big else small, topEnd = if (i == 0) big else small,
                bottomStart = if (i == rows.lastIndex) big else small, bottomEnd = if (i == rows.lastIndex) big else small,
            )
            Surface(shape = shape, color = if (selected) MaterialTheme.colorScheme.secondaryContainer else MaterialTheme.colorScheme.surfaceContainerHigh, modifier = Modifier.fillMaxWidth().animateContentSize()) {
                Column(Modifier.padding(vertical = 4.dp)) { row() }
            }
        }
    }
}

/** A section's heading (small, in the theme's colour). */
@Composable
fun Section(text: String) {
    Text(
        text,
        Modifier.padding(start = 32.dp, end = 32.dp, top = 24.dp, bottom = 8.dp),
        style = MaterialTheme.typography.labelLarge,
        color = MaterialTheme.colorScheme.primary,
    )
}

/** The rows on a card: its colour through them. */
@Composable
fun rowColors(): ListItemColors {
    // (the text in the tile's own colour for text: on a selected tile's colour, its dark one; the
    // second lines a little fainter)
    val text = LocalContentColor.current
    return ListItemDefaults.colors(
        containerColor = Color.Transparent,
        headlineColor = text,
        overlineColor = text.copy(alpha = 0.8f),
        supportingColor = text.copy(alpha = 0.8f),
        leadingIconColor = text.copy(alpha = 0.8f),
        trailingIconColor = text.copy(alpha = 0.8f),
    )
}

/** A note on a screen (why something can't be done). */
@Composable
fun Note(text: String, error: Boolean = false) {
    Text(
        text,
        Modifier.padding(horizontal = 32.dp, vertical = 8.dp),
        style = MaterialTheme.typography.bodyMedium,
        color = if (error) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
    )
}
