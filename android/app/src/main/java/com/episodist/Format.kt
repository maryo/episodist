package com.episodist

import java.util.Locale

/** "3,5 GB", "850 MB" (the language's decimal mark). */
fun size(bytes: Long): String =
    if (bytes >= 1_000_000_000) String.format(Locale.getDefault(), "%.1f GB", bytes / 1e9) else "${bytes / 1_000_000} MB"

/** "1,5/3,4 GB" (one unit when both have it), "850 MB/3,4 GB". */
fun sizes(done: Long, total: Long): String {
    val a = size(done)
    val b = size(total)
    return if (a.substringAfterLast(' ') == b.substringAfterLast(' ')) "${a.substringBeforeLast(' ')}/$b" else "$a/$b"
}

/** "4,2 MB/s", "350 kB/s". */
fun rate(bytesASecond: Long): String =
    if (bytesASecond >= 1_000_000) String.format(Locale.getDefault(), "%.1f MB/s", bytesASecond / 1e6) else "${bytesASecond / 1_000} kB/s"

/** "4–10" for a run of numbers, "1, 3, 5" else. */
fun episodes(list: List<Int>): String {
    if (list.isEmpty()) return ""
    val s = list.sorted()
    return if (s.last() - s.first() == s.size - 1 && s.size > 2) "${s.first()}–${s.last()}" else s.joinToString(", ")
}
