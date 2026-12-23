package io.github.sokolcloud.rustket.ui

import android.content.res.AssetManager
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.NoticeBlock
import io.github.sokolcloud.rustket.app.NoticeBlocks
import io.github.sokolcloud.rustket.app.NoticeJoint
import java.io.IOException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

private sealed interface NoticesState {
    data object Loading : NoticesState

    data class Shown(val blocks: List<NoticeBlock>) : NoticesState

    data object Failed : NoticesState
}

/**
 * The app's third-party notices (the asset written by build-rust.sh), read and cut into blocks
 * off the main thread. The text lives only while the screen is shown. A selection (also "Select
 * all") covers only the blocks on screen: the lazy list composes no others.
 */
@Composable
fun NoticesScreen(padding: PaddingValues) {
    val assets = LocalContext.current.assets
    val state by produceState<NoticesState>(NoticesState.Loading, assets) {
        value = withContext(Dispatchers.IO) { load(assets) }
    }
    Box(
        modifier = Modifier.fillMaxSize().padding(padding).consumeWindowInsets(padding),
        contentAlignment = Alignment.TopCenter,
    ) {
        val column = Modifier.widthIn(max = Widths.Form).fillMaxWidth().padding(horizontal = 24.dp, vertical = 16.dp)
        when (val s = state) {
            NoticesState.Loading -> Box(column) { LoadingRing(size = 24.dp, strokeWidth = 2.dp) }
            NoticesState.Failed -> Box(column) { ErrorLine(str(R.string.app_error)) }
            is NoticesState.Shown -> {
                val list = rememberLazyListState()
                // The keys outside of the selection: they scroll also while it has the focus. The text has its own margin for the ring.
                Box(Modifier.widthIn(max = Widths.Form).fillMaxWidth().keyScroll(list, ringGap = 0.dp) { list.layoutInfo.viewportSize.height }) {
                    Selectable {
                        LazyColumn(
                            state = list,
                            modifier = Modifier.fillMaxWidth(),
                            contentPadding = PaddingValues(vertical = 16.dp),
                        ) {
                            itemsIndexed(s.blocks) { i, block ->
                                val top = if (i > 0 && block.joint == NoticeJoint.PARAGRAPH) 12.dp else 0.dp
                                Text(
                                    block.text,
                                    style = MaterialTheme.typography.bodySmall,
                                    softWrap = true,
                                    modifier = Modifier.padding(start = 24.dp, end = 24.dp, top = top),
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

private fun load(assets: AssetManager): NoticesState = try {
    val text = assets.open(NoticeBlocks.ASSET).use { it.readBytes() }.decodeToString()
    NoticesState.Shown(NoticeBlocks.split(text))
} catch (_: IOException) {
    NoticesState.Failed
}
