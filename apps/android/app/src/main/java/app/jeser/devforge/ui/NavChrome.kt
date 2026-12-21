package app.jeser.devforge.ui

/**
 * Téléphone : la barre du bas se cache dans une conversation (ou la création d'un bot)
 * et dès que le clavier est ouvert, pour ne pas avaler la saisie.
 */
internal fun hidePhoneNav(immersive: Boolean, imeBottomPx: Int): Boolean =
    immersive || imeBottomPx > 0
