package com.episodist

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp

// The pieces of the screens, as Android's own apps (and Cast Relay's) have them.

/** A section: its heading, its rows on one rounded card. */
@Composable
fun Group(title: String?, content: @Composable ColumnScope.() -> Unit) {
    title?.let { Section(it) }
    Surface(
        shape = RoundedCornerShape(24.dp),
        color = MaterialTheme.colorScheme.surfaceContainer,
        modifier = Modifier.padding(horizontal = 16.dp).fillMaxWidth(),
    ) {
        Column(Modifier.padding(vertical = 8.dp), content = content)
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
fun rowColors() = ListItemDefaults.colors(containerColor = Color.Transparent)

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
