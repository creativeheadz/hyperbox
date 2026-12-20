import QtCore
import QtQuick
import QtQuick.Layouts
import Hyperbox
import Hyperbox.Ui

FocusScope {
    id: root
    objectName: "calendarWeekPage"
    signal mailRequested(int reason)
    signal settingsRequested(int reason)
    // A booking page that lives in Settings › Booking: "setup", "new", "et:<id>".
    signal bookingSettingsRequested(string view)
    signal moreRequested(Item anchor)
    signal sidebarExpansionRequested(bool expanded)
    // Add account (Main.qml): no account here can have a calendar.
    signal addAccountRequested()
    // One account choice for both apps (sidebar.md rule 2): the rail's account, -1 for all.
    property real accountScope: -1
    signal accountScopeRequested(real account)
    // The app rail in Main.qml, and the window's width beside it.
    property Item appRail: null
    property real frameWidth: width
    readonly property bool railShown: !compact || navigationOpen
    readonly property bool panelShown: docked ? sidebarExpanded : navigationOpen
    property bool embedded: false
    property bool workspaceActive: true
    property bool workspaceMenuOpen: false
    property bool sidebarExpanded: true
    readonly property bool activePage: visible && enabled && workspaceActive
    readonly property bool docked: frameWidth >= Theme.widthExpanded
    readonly property bool compact: frameWidth < Theme.widthMedium
    property bool navigationOpen: false
    readonly property real panelProgress: panelMotion.progress
    readonly property real contentLeft: compact ? 0 : dockMotion.visualWidth
    // Islands: the sidebar on the chrome, the calendar as one island beside it.
    readonly property bool islands: Theme.islands && !compact
    readonly property int islandGap: islands ? 6 : 0
    readonly property bool navCover: navigationOpen && !docked
    property Item returnFromNavigation
    property int leaveReason: Qt.TabFocusReason
    property bool settingsFromNavigation: false
    property bool settingsFooterOpener: false
    property Item workspaceFocus
    readonly property string retainedKind: drafts.retained?.kind ?? ""
    readonly property bool writingDraft: drafts.writing
    readonly property bool suspending: drafts.suspending
    readonly property bool draftReadFailed: drafts.readFailed
    readonly property bool draftAvailable: !drafts.reading && !drafts.recoveryNeeded
    property string expandedAccount: accounts.length ? accounts[0].key : ""
    // The accounts whose calendar group is open in the panel: none at first, then as the person
    // left them (sidebar.md S11).
    property var openGroups: []
    Settings {
        location: AppInfo.settingsFile
        category: "calendar"
        property string openGroups: "[]"
        Component.onCompleted: {
            try { root.openGroups = JSON.parse(openGroups) } catch (e) {}
            root.openGroupsChanged.connect(() => openGroups = JSON.stringify(root.openGroups))
        }
    }
    property date navigationMonth: new Date(viewDate.getFullYear(), viewDate.getMonth(), 1, 12)
    readonly property bool hasRetainedDraft: retainedKind !== ""
    WorkspaceTransition {
        id: panelMotion
        shown: root.navigationOpen
        animate: root.ready && root.activePage
        duration: root.compact ? Theme.duration.push : Theme.duration.base
    }
    WorkspaceDockMotion {
        id: dockMotion
        expanded: root.docked && root.sidebarExpanded
        animate: root.activePage && root.docked
    }
    function focusNavigationToggle(reason = Qt.TabFocusReason) {
        if (compact) toolbar.backButton.forceActiveFocus(reason)
        else appRail?.focusToggle(reason)
    }
    function focusDestination(reason = Qt.TabFocusReason) {
        if (compact && !navigationOpen) toolbar.backButton.forceActiveFocus(reason)
        else if (navigationOpen || docked && sidebarExpanded) expandedNav.item?.focusDestination(reason)
        else appRail?.focusCurrent(reason)
    }
    function toggleNavigation(reason = Qt.TabFocusReason) {
        if (!activePage) return
        if (docked) {
            const next = !sidebarExpanded
            if (!embedded) sidebarExpanded = next
            sidebarExpansionRequested(next)
            Qt.callLater(() => focusNavigationToggle(reason))
        } else if (navigationOpen) closeNavigation(reason)
        else {
            returnFromNavigation = root.Window.window?.activeFocusItem
            navigationOpen = true
            Qt.callLater(() => focusDestination(reason))
        }
    }
    // The rail's Calendar button while the calendar shows: stay, and close the first page.
    function chooseCalendar(reason = Qt.TabFocusReason) {
        cancelWorkspaceLeave()
        closeNavigation(reason)
    }
    function closeNavigation(reason = Qt.TabFocusReason) {
        if (!navigationOpen) return
        navigationOpen = false
        if (!activePage) return
        if (returnFromNavigation?.visible && returnFromNavigation.enabled)
            returnFromNavigation.forceActiveFocus(reason)
        else focusNavigationToggle(reason)
        returnFromNavigation = null
    }
    function restoreWorkspaceFocus(reason = Qt.TabFocusReason) {
        if (!activePage) return
        if (workspaceFocus?.visible && workspaceFocus.enabled)
            workspaceFocus.forceActiveFocus(reason)
        else focusDestination(reason)
        workspaceFocus = null
    }
    function readRetainedDraft() {
        if (ready) drafts.read()
    }
    onEmbeddedChanged: readRetainedDraft()
    function restoreAfterSettings(reason = Qt.TabFocusReason) {
        if (settingsFromNavigation && !docked) navigationOpen = true
        settingsFromNavigation = false
        Qt.callLater(() => {
            if (!activePage) return
            if (settingsFooterOpener) {
                if (appRail) appRail.focusSettings(reason)
                else focusDestination(reason)
                workspaceFocus = null
            } else restoreWorkspaceFocus(reason)
            settingsFooterOpener = false
        })
    }
    function currentDraft() {
        if (quickCreate.item?.visible) {
            const form = quickCreate.item
            return { version: 1, kind: "create", calendarKey: form.calendarKey,
                day: Qt.formatDate(draftDay,"yyyy-MM-dd"), first: draftFirst, last: draftLast, fields: form.draftFields() }
        }
        if (eventEditor.item?.visible) {
            const form = eventEditor.item
            return { version: 1, kind: "edit", calendarKey: form.occurrence.calendarKey, fields: form.draftFields() }
        }
        return null
    }
    CalendarWorkspaceDraft {
        id: drafts
        model: root.weekModel
        persistent: root.embedded
        snapshotForm: root.currentDraft
        onSuspendForm: kind => {
            if (kind === "create") quickCreate.item?.close()
            else eventEditor.item?.close()
        }
        onLeaveReady: destination => {
            if (destination === "settings") root.settingsRequested(root.leaveReason)
            else root.mailRequested(root.leaveReason)
        }
    }
    function cancelWorkspaceLeave() { drafts.cancelLeave() }
    function prepareWorkspaceLeave(destination = "mail", reason = Qt.TabFocusReason) {
        if (!drafts.leaveApproved) {
            leaveReason = reason
            workspaceFocus = root.Window.window?.activeFocusItem
            settingsFromNavigation = destination === "settings" && navigationOpen
            settingsFooterOpener = destination === "settings" && workspaceFocus?.objectName === "workspaceSettings"
        }
        return drafts.prepareLeave(destination)
    }
    function resumeDraft() {
        const draft = drafts.retained
        if (!draft || !activePage || suspending || !draftAvailable) return
        if (!accounts.some(account => account.calendars.some(cal => cal.key === draft.calendarKey && cal.writable))) {
            actionToast.message = qsTr("This calendar is no longer available to edit.")
            actionToast.show()
            return
        }
        drafts.retained = null
        if (draft.kind === "create") {
            if (!writableCalendars.some(cal => cal.value === draft.calendarKey)) chooseScope(draft.calendarKey)
            quickCreate.active = true
            draftDay = parseDate(draft.day); draftFirst = draft.first; draftLast = draft.last
            formAnchor = null
            quickCreate.item.restoreFields(draft.fields)
        } else {
            selectedKey = draft.fields.occurrence.key
            eventEditor.active = true
            eventEditor.item.restoreFields(draft.fields)
        }
    }
    function openShortcuts(via) { if (activePage) commands.openShortcuts(via) }
    // What Calendar gives the window's command palette, and when Ctrl K may open it.
    readonly property var commandSources: commands.sources
    readonly property bool paletteKeys: calendarKeys || activePage && bookingView !== "" && !workspaceMenuOpen
    CalendarCommands { id: commands; page: root }
    onDockedChanged: if (navigationOpen) closeNavigation()
    onCompactChanged: {
        if (navigationOpen) closeNavigation()
        if (ready && wideViewMode === "month" && compactViewMode === "month") selectDate(viewDate, "view", true)
    }

    property bool gravatar: false
    property bool demoMode: MailService.nowMs > 0

    // The bookings list in place of the week (artboard BookAppBookings): "bookings", "" for the
    // calendar. Other booking pages open in Settings › Booking. `bookingToOpen`: a booking the
    // list opens, and the action it starts there ("cancel", "reschedule", "ask").
    property string bookingView: ""
    property string bookingToOpen: ""
    property string bookingAction: ""
    // The booking an event is (BookingKit's index by times).
    function bookingOf(event) { return BookingKit.bookingOf(event) }
    function openBooking(view, booking = "", action = "") {
        if (view !== "bookings") return root.bookingSettingsRequested(view)
        if (!activePage && !embedded) return
        dismissDraft()
        if (details.item?.visible) details.item.close()
        bookingToOpen = booking
        bookingAction = action
        bookingView = view
        closeNavigation()
        Qt.callLater(() => bookingPane.forceActiveFocus(Qt.OtherFocusReason))
    }
    // A booking change while the window is active, with "Show".
    function bookingNotice(text, open) {
        conflictToastFor(text, { icon: "calendar", action: qsTr("Show"), onAct: open })
    }
    function bookingCopied(title) {
        actionToast.message = qsTr("Copied the link to %1").arg(title)
        actionToast.show()
    }
    function closeBooking() {
        bookingView = ""
        bookingToOpen = ""
        Qt.callLater(() => restoreWorkspaceFocus(Qt.OtherFocusReason))
    }
    readonly property date today: demoMode ? parseDate(weekModel.initialDate) : new Date(Format.clockMs)
    readonly property int firstDay: demoMode ? 1 : Format.locale.firstDayOfWeek % 7

    // What the person asked for changes at once (the view switch, the keys). What is on the screen,
    // `frame`, changes when the data for it is there: the old frame holds until then, and one
    // motion takes it to the new one (calendar.md M1–M7, M11–M15; docs/adr/0012).
    property string wideViewMode: "week"
    property string compactViewMode: "day"
    readonly property string viewMode: compact ? compactViewMode : wideViewMode
    property date viewDate: today
    onViewDateChanged: navigationMonth = new Date(viewDate.getFullYear(), viewDate.getMonth(), 1, 12)
    // The first day of the data for the view asked for: a week start, or any day after a swipe.
    property date requestedStart: weekOf(today)
    readonly property var week: frame.data
    readonly property date rangeStart: frame.start
    readonly property string shownMode: frame.mode
    readonly property int dayCount: frame.days
    readonly property int firstVisibleDay: frame.first
    // A view change from a person animates (M5); one from a new window width does not.
    property bool viewChangeAnimated: false
    // `via`: the path a person took (docs/adr/0026); empty for a change the app makes.
    function changeView(mode, immediate = false, via = "") {
        if (mode === viewMode) return
        if (via) Analytics.calendarView(mode, via)
        viewChangeAnimated = !immediate
        if (compact) compactViewMode = mode
        else wideViewMode = mode
    }
    onViewModeChanged: {
        const animated = viewChangeAnimated
        viewChangeAnimated = false
        if (ready) selectDate(viewDate, "view", !animated)
    }
    // `kind` "adopt": the month a sideways swipe or wheel already slid into place (no motion).
    function stepRange(step, immediate = false, kind = "range") {
        if (viewMode === "month") {
            const last = new Date(viewDate.getFullYear(), viewDate.getMonth()+step+1,0).getDate()
            selectDate(new Date(viewDate.getFullYear(),viewDate.getMonth()+step,Math.min(last,viewDate.getDate()),12), kind, immediate)
        } else selectDate(addDays(viewDate, step * (viewMode === "day" ? 1 : 7)), "range", immediate)
    }
    // M4: Today also puts the now line a third from the top, once the frame with today shows.
    function goToday(immediate = false) {
        scrollToNow = viewMode !== "month"
        selectDate(today, "range", immediate)
        if (scrollToNow && frame.mode === viewMode && utcDay(weekOf(today)) === utcDay(frame.start)) {
            scrollToNow = false
            range.scrollToNow()
        }
    }
    property bool scrollToNow: false
    property string scope: ""
    property var hiddenCalendars: []
    // The accounts of the range on the screen. A new range most often has the same accounts: the
    // list stays the same object then, so the palette, the notices and the sidebar do not build
    // every event color and row again on each step.
    property var accounts: []
    property string accountsText: "[]"
    onWeekChanged: {
        const list = week.accounts ?? []
        const text = JSON.stringify(list)
        if (text === accountsText) return
        accountsText = text
        accounts = list
    }
    readonly property var events: week.events ?? []
    readonly property string scopeName: {
        for (const account of accounts) {
            if (scope === account.key) return account.name
            const calendar = account.calendars.find(cal => cal.key === scope)
            if (calendar) return calendar.name + " · " + account.name
        }
        return ""
    }
    readonly property string windowTitle: (scopeName || qsTr("Unified Calendar")) + " · Hyperbox"
    readonly property var busyDays: {
        const counts = Array(band.mode === "month" ? 42 : 7).fill(0)
        for (const event of band.data.events ?? []) {
            const limit = Math.min(counts.length, event.day + (event.allDay ? event.span : 1))
            for (let day = event.day; day < limit; ++day) counts[day]++
        }
        return counts
    }
    readonly property string searchText: toolbar.search.text.trim().toLocaleLowerCase()
    function matches(e) {
        return !searchText || (e.title + " " + e.location + " " + e.calendar).toLocaleLowerCase().includes(searchText)
    }
    readonly property var visibleEvents: events.filter(e =>
        (shownMode !== "day" || (e.day <= firstVisibleDay && e.day + e.span > firstVisibleDay)) && matches(e))
    readonly property int hourHeight: range.hourHeight
    readonly property int todayColumn: Math.round((utcDay(today) - utcDay(rangeStart)) / 86400000)
    readonly property date clock: demoMode ? new Date(today.getFullYear(), today.getMonth(), today.getDate(), 14, 20)
                                           : new Date(Format.clockMs)
    readonly property int nowMinute: clock.getHours() * 60 + clock.getMinutes()
    property string selectedKey: ""
    readonly property var writableCalendars: {
        const choices = []
        for (const account of accounts) {
            for (const cal of account.calendars) {
                if (cal.writable && (!scope || account.key === scope || cal.key === scope))
                    choices.push({value: cal.key, label: cal.name, hint: cal.name.trim().toLowerCase() === account.name.trim().toLowerCase() ? "" : account.name,
                        account: account.tone, accountKey: account.key, address: account.address ?? "", primary: cal.primary, shade: cal.shade,
                        // The calendar's color, as the sidebar shows it.
                        color: eventPalette.eventColors(account.tone, cal.shade, cal.key).bar})
            }
        }
        return choices
    }
    readonly property var defaultCalendar: writableCalendars.find(c => c.value === scope)
        || writableCalendars.find(c => c.accountKey === scope && c.primary)
        || writableCalendars.find(c => c.accountKey === scope)
        || writableCalendars.find(c => c.primary) || writableCalendars[0]
    property date draftDay: rangeStart
    property int draftColumn: 0
    property int draftFirst: 0
    property int draftLast: 0
    readonly property bool pickingSlot: range.front?.picking ?? false
    property Item formAnchor: null
    readonly property bool creating: quickCreate.item?.visible ?? false
    function cancelPicking() { if (range.front) range.front.picking = false }
    function createOnDate(date, minute = 540, anchor = null, point = null) {
        if (!activePage || !defaultCalendar || creating || editing || !draftAvailable) return
        if (hasRetainedDraft) { resumeDraft(); return }
        const column = Math.round((utcDay(date) - utcDay(rangeStart)) / 86400000)
        draftDay = date
        draftColumn = column
        draftFirst = Math.max(0, Math.min(1425, Math.floor(minute / 15) * 15))
        draftLast = Math.min(1440, draftFirst + 60)
        if (!anchor && shownMode !== "month" && column >= firstVisibleDay && column < firstVisibleDay + dayCount && range.front) {
            const grid = range.front.grid
            const top = draftFirst * hourHeight / 60
            if (top < grid.contentY || top + hourHeight > grid.contentY + grid.height)
                grid.contentY = Math.max(0, Math.min(grid.contentHeight - grid.height, top - hourHeight))
            anchor = range.front.slot
        }
        openQuickCreate(anchor || (root.compact ? toolbar.backButton : navHost), point)
    }
    function openQuickCreate(anchor, point = null) {
        if (!draftAvailable || !defaultCalendar) return
        if (hasRetainedDraft) { resumeDraft(); return }
        if (details.item?.visible) details.item.close()
        tooltipAnchor = null
        formAnchor = anchor
        quickCreate.active = true
        if (quickCreate.item) {
            quickCreate.item.anchorPoint = point
            quickCreate.item.begin(defaultCalendar.value, weekModel.newEventId())
        }
    }
    function dismissDraft() {
        cancelPicking()
        if (quickCreate.item?.visible && !quickCreate.item.saving) quickCreate.item.close()
    }
    property Item tooltipAnchor: null
    readonly property bool calendarsAvailable: accounts.some(a => a.calendars.length > 0 && (!scope.startsWith("a:") || scope === a.key))
    readonly property var scopedAccounts: accounts.filter(a => !scope || a.key === scope || a.calendars.some(c => c.key === scope))
    readonly property var syncAccounts: scopedAccounts.filter(a => a.connected).map(a => a.key)
    readonly property var connectAccounts: scopedAccounts.filter(a => (a.google || a.caldav) && !a.connected)
    // The providers of the accounts that cannot have a calendar (Proton), each named once. A
    // Microsoft account is never one: its calendar comes with the Microsoft sign-in.
    readonly property var calendarless: [...new Set(scopedAccounts
        .filter(a => a.calendarless && !a.calendars.length)
        .map(a => a.provider || a.service || a.name))]
    // The page scoped to one account that has no calendar and cannot turn one on, while another
    // account has a calendar or can turn one on (artboard CalendarTurnOn partial "proton").
    readonly property var calendarlessScope: {
        const shown = a => a.connected || a.calendars.length > 0 || a.google || a.caldav
        const account = scope.startsWith("a:") ? accounts.find(a => a.key === scope) : null
        return account && !shown(account) && accounts.some(shown) ? account : null
    }
    // The account whose calendar connects now, or whose first sync and done play on the setup
    // page: it stays an off row until the week takes the page.
    readonly property string connectingKey: sync.authorizing || sync.connecting || setup.keeping
    // The sidebar (artboard CalendarTurnOn "partial"): the accounts with their calendars on, then
    // every account whose calendar can be turned on. Other accounts are not listed.
    readonly property var offAccounts: accounts.filter(a => !a.connected && !a.calendars.length && (a.google || a.caldav) || a.key === connectingKey)
    readonly property var calendarAccounts: accounts.filter(a => (a.connected || a.calendars.length > 0) && a.key !== connectingKey)
    readonly property var sidebarAccounts: calendarAccounts.concat(offAccounts)
    // The first calendar connected from the setup page: when its done has played, the accounts
    // still off pulse twice.
    property bool firstConnect: false
    property int offPulses: 0
    readonly property string weekStart: Qt.formatDate(requestedStart, "yyyy-MM-dd")
    readonly property var weeksToSync: Array.from({length:viewMode === "month" ? 6 : 1},(_,i) => Qt.formatDate(addDays(requestedStart,i*7),"yyyy-MM-dd"))
    property bool meetFailed: false
    property bool ready: false
    readonly property bool setupVisible: !demoMode && week.startDate !== undefined && !calendarsAvailable
    // The setup page also holds the page after the first connection, until its done has played.
    readonly property bool setupShown: setupVisible || setup.holding
    CalendarSync {
        id: sync
        model: root.weekModel
        active: root.ready && root.activePage
        accounts: root.accounts
        scopedAccounts: root.scopedAccounts
        syncAccounts: root.syncAccounts
        weeks: root.weeksToSync
        reload: () => root.reload()
        onConsentStarted: {
            root.browserFailed = false
            root.consentUrl = ""
        }
        onConnected: key => {
            root.firstConnect = setup.visible && !root.accounts.some(a => a.calendars.length > 0)
            setup.accountConnected(key)
        }
    }
    readonly property alias syncStates: sync.states
    readonly property alias authorizing: sync.authorizing
    readonly property bool syncBusy: sync.busy
    readonly property var notices: sync.notices
    function noticeFor(key) { return sync.noticeFor(key) }
    function refreshDue(forceKey = "") { sync.refreshDue(forceKey) }
    function startConsent(account, password = "") { sync.startConsent(account, password) }
    readonly property bool hasCurrentDay: todayColumn >= firstVisibleDay && todayColumn < firstVisibleDay + dayCount
    readonly property bool narrow: width < 850

    function parseDate(value) {
        const p = value.split("-").map(Number)
        return new Date(p[0], p[1] - 1, p[2], 12)
    }
    function utcDay(value) { return Date.UTC(value.getFullYear(), value.getMonth(), value.getDate()) }
    function addDays(value, offset) { return new Date(value.getFullYear(), value.getMonth(), value.getDate() + offset, 12) }
    function daysBetween(from, to) { return controller.daysBetween(from, to) }
    function weekOf(value) { return controller.weekOf(value) }
    function weekNumber(value) { return toolbar.weekNumber(value) }
    function key(date) { return controller.key(date) }
    CalendarRangeController {
        id: controller
        model: root.weekModel
        range: range
        month: monthView
        firstDay: root.firstDay
        scope: root.scope
        hidden: root.hiddenCalendars
        active: root.activePage
        onCommitted: (next, old, update) => {
            if (root.scrollToNow && next.mode !== "month" && next.mode === root.viewMode) {
                root.scrollToNow = false
                range.scrollToNow()
            }
            const data = next.data
            if (root.scope && data.startDate && !(data.accounts || []).some(a => a.key === root.scope || a.calendars.some(c => c.key === root.scope)))
                Qt.callLater(root.resetMissingScope)
            if (root.selectedKey) Qt.callLater(root.updateOpenCard)
            if (root.foundConflicts.length) Qt.callLater(root.announceConflicts)
        }
    }
    readonly property alias frame: controller.frame
    readonly property alias band: controller.band
    readonly property alias pending: controller.pending
    // What each write changed, by request: it decides how the grid shows the result (M11, M12, M14).
    readonly property var writeKinds: new Map()
    function queueAnswered(requestId, message) {
        controller.nextKind = writeKinds.get(requestId) ?? "refresh"
        writeKinds.delete(requestId)
        actionToast.message = message
        actionToast.show()
    }
    // The conflict choices by request (what the person picked, on which event), and the
    // conflicts the engine found since the last read, for one toast.
    readonly property var conflictChoices: new Map()
    // The open Event card (a popup is not in the item tree): its tests read it.
    readonly property var eventCard: details.item?.opened ? details.item : null
    property var foundConflicts: []
    function chooseConflict(event, keep) {
        const c = event?.conflict
        if (!c) return
        const request = weekModel.newEventId()
        conflictChoices.set(request, { keep: keep, uid: c.uid, calendar: c.calendar, kind: c.kind,
            title: c.title || event.title, provider: c.provider, key: event.key })
        if (keep) weekModel.keepMine(c.calendar, c.uid, request)
        else weekModel.useProvider(c.calendar, c.uid, request)
    }
    function undoConflict(request) {
        const choice = conflictChoices.get(request)
        if (!choice) return
        const keep = weekModel.newEventId()
        conflictChoices.set(keep, Object.assign({}, choice, { keep: true, undo: true }))
        weekModel.undoProvider(request, keep)
    }
    function blockFor(key, item = range.front) {
        if (!item) return null
        if (item.occurrence?.key === key && item.visible && item.hasOwnProperty("conflicted")) return item
        for (let i = 0; i < item.children.length; ++i) {
            const found = blockFor(key, item.children[i])
            if (found) return found
        }
        return null
    }
    function showConflict(key) {
        const event = events.find(e => e.key === key)
        const block = event ? blockFor(key) : null
        if (block) showDetails(block, event)
        return !!block
    }
    // A notification's click: the event's day, then its card once its block is laid
    // out. The events can come before their blocks, so it looks again for up to 2 s.
    property string openingKey: ""
    function openEvent(key, date) {
        openingKey = key
        selectDate(parseDate(date))
        opening.attempts = 0
        opening.restart()
    }
    Timer {
        id: opening
        property int attempts: 0
        interval: 50
        repeat: true
        onTriggered: {
            if (root.showConflict(root.openingKey) || ++attempts >= 40) {
                root.openingKey = ""
                stop()
            }
        }
    }
    function conflictToastFor(message, options = {}) {
        conflictToast.message = message
        conflictToast.tone = options.tone ?? ""
        conflictToast.icon = options.icon ?? "check"
        conflictToast.action = options.action ?? ""
        conflictToast.kbd = options.kbd ?? ""
        conflictToast.lifetime = options.lifetime ?? Theme.timing.durationToastLife
        conflictToast.onAct = options.onAct ?? null
        // A toast that fades out (its Undo was just clicked) opens again.
        if (conflictToast.opened) conflictToast.show()
        else conflictToast.open()
    }
    function conflictChoice(request, state, message) {
        const choice = conflictChoices.get(request)
        if (!choice) return
        const card = details.item
        const shown = card?.opened && card.conflict?.uid === choice.uid
        if (shown && state !== "taken") card.choosing = ""
        const title = choice.title, provider = choice.provider
        switch (state) {
        case "keeping":
        case "undone":
            conflictToastFor(choice.kind === "deleted" ? qsTr("Added “%1” to %2 again").arg(title).arg(provider)
                : choice.kind === "deletedHere" ? qsTr("Deleted “%1”").arg(title)
                : qsTr("Kept your version of “%1”").arg(title))
            break
        case "keptOffline":
            conflictToastFor(qsTr("Kept your version of “%1”. It syncs when you are back online").arg(title), { icon: "wifi-off" })
            break
        case "taken":
            if (shown) card.choosing = ""
            conflictToastFor(choice.kind === "deleted" ? qsTr("Removed “%1”").arg(title)
                : qsTr("Took the %1 version of “%2”").arg(provider).arg(title),
                { action: qsTr("Undo"), kbd: Keymap.hint("app.undo"), lifetime: 6000, onAct: () => root.undoConflict(request) })
            break
        case "failed":
            if (choice.keep && shown) {
                card.refused = message
            } else {
                conflictToastFor(choice.keep ? qsTr("Hyperbox could not keep your version of “%1”. %2 refused the change.").arg(title).arg(provider) : message,
                    { tone: "error", action: choice.keep ? qsTr("Show") : "", onAct: () => root.showConflict(choice.key) })
            }
            conflictChoices.delete(request)
            break
        default:
            conflictChoices.delete(request)
        }
    }
    function announceConflicts() {
        if (!foundConflicts.length) return
        const shown = foundConflicts.map(f => events.find(e => e.conflict?.calendar === f.calendar && e.conflict?.uid === f.uid)).filter(Boolean)
        foundConflicts = []
        if (!shown.length) return
        const first = shown[0]
        conflictToastFor(shown.length === 1
            ? qsTr("%1 has a newer version of “%2”. Yours is kept.").arg(first.conflict.provider).arg(first.title)
            : qsTr("%1 has newer versions of %2 events. Yours are kept.").arg(first.conflict.provider).arg(shown.length),
            { icon: "alert", action: qsTr("Show"), onAct: () => root.showConflict(first.key) })
    }
    function request(kind, immediate = false) {
        controller.request(kind, immediate, { mode: viewMode, date: viewDate, start: requestedStart })
    }
    function commit(req, json) { controller.commit(req, json) }
    function reload(kind = "refresh") { if (ready) request(kind) }
    function selectDate(date, kind = "range", immediate = false) {
        viewDate = date
        requestedStart = controller.dataStart(viewMode, date)
        if (details.item?.opened) details.item.close()
        dismissDraft()
        request(kind, immediate)
    }
    // M3: a swipe or a sideways wheel moved the days by `days`.
    function shiftDays(days, settled) {
        if (shownMode === "month" || !days) return
        const firstDayShown = addDays(frame.start, frame.first + days)
        viewDate = shownMode === "day" ? firstDayShown : addDays(viewDate, days)
        requestedStart = shownMode === "day" ? weekOf(firstDayShown) : firstDayShown
        if (details.item?.opened) details.item.close()
        dismissDraft()
        request(settled ? "adopt" : "shift")
    }
    // The month moved by `weeks` rows: a swipe settled ("adopt", from the weeks on the screen) or
    // wheel notches ("notch", from the last weeks asked for). The month most in view leads.
    function shiftWeeks(weeks, kind) {
        if (shownMode !== "month" || !weeks) return
        requestedStart = addDays(kind === "adopt" ? frame.start : requestedStart, weeks * 7)
        const focus = addDays(requestedStart, 17)
        if (focus.getMonth() !== viewDate.getMonth() || focus.getFullYear() !== viewDate.getFullYear())
            viewDate = new Date(focus.getFullYear(), focus.getMonth(), 1, 12)
        if (details.item?.opened) details.item.close()
        dismissDraft()
        request(kind)
    }
    function openDay(date) {
        viewDate = date
        if (viewMode === "day") selectDate(date, "view")
        else changeView("day", false, "button")
    }
    function resetMissingScope() {
        if (scope && week.startDate && !accounts.some(a => a.key === scope || a.calendars.some(c => c.key === scope)))
            chooseScope("")
    }
    function chooseScope(key) {
        if (scope === key) return
        dismissDraft()
        scope = key
        request("scope")
        // Going to a calendar opens its group, for the way back to all accounts.
        const owner = accounts.find(a => a.calendars.some(c => c.key === key))
        if (owner && !openGroups.includes(owner.key)) openGroups = openGroups.concat([owner.key])
        const account = accountOf(key)
        if (account !== accountScope) accountScopeRequested(account)
    }
    // The mail account id of a scope: an account's key ("a:3") or one of its calendars; -1 for all.
    function accountOf(key) {
        const owner = accounts.find(a => a.key === key || a.calendars.some(c => c.key === key))
        const id = (owner?.key ?? key).startsWith("a:") ? Number((owner?.key ?? key).slice(2)) : -1
        return key === "" ? -1 : id
    }
    // The rail chose an account: the calendar shows it, unless one of its calendars is chosen.
    onAccountScopeChanged: {
        if (accountOf(scope) === accountScope) return
        dismissDraft()
        scope = accountScope < 0 ? "" : "a:" + accountScope
        request("scope")
    }
    // Shows only this calendar of its account; when it is already the only one, all of them again.
    function showOnly(key) {
        const others = (accounts.find(a => a.calendars.some(c => c.key === key))?.calendars ?? [])
            .map(c => c.key).filter(k => k !== key)
        const alone = !hiddenCalendars.includes(key) && others.every(k => hiddenCalendars.includes(k))
        hiddenCalendars = alone ? hiddenCalendars.filter(k => !others.includes(k))
            : [...hiddenCalendars.filter(k => k !== key && !others.includes(k)), ...others]
        request("calendars")
    }
    function toggleCalendar(key) {
        hiddenCalendars = hiddenCalendars.includes(key) ? hiddenCalendars.filter(k => k !== key) : [...hiddenCalendars, key]
        request("calendars")
    }
    function clockText(minute, axis) {
        const value = new Date(2000, 0, 1, 0, minute)
        let format = demoMode ? "h:mm AP" : Format.locale.timeFormat(Locale.ShortFormat).replace(/\s*t+$/, "")
        if (axis && value.getMinutes() === 0 && format.match(/ap/i)) format = format.replace(/[:.]mm/, "")
        return Format.locale.toString(value, format)
    }
    function rangeText(event) {
        if (event.allDay) return qsTr("All day")
        let start = clockText(event.startMinute, true)
        const end = clockText(event.endMinute, true)
        const suffix = end.match(/\s+(AM|PM)$/i)
        if (suffix && start.endsWith(suffix[0])) start = start.slice(0, -suffix[0].length)
        return start + " – " + end
    }
    // M11: an Event moves by drag when its calendar is writable. With guests, the move would send
    // updates, and that question has no design yet; recurring Events move this occurrence only.
    function canMove(e) {
        return e.editable && !e.cancelled && !(e.guests ?? []).some(g => g.status !== "organizer")
    }
    function moveEvent(e, startMs, endMs) {
        Analytics.count("event_move", "drag")
        const id = weekModel.newEventId()
        writeKinds.set(id, "move")
        range.settleKey = e.key
        weekModel.updateEvent(JSON.stringify({ key: e.key, etag: e.etag ?? "", title: e.title, addMeet: false,
            guests: (e.guests ?? []).map(g => g.email).filter(Boolean), removedGuests: [], startMs: startMs, endMs: endMs }), id)
    }
    function showDetails(item, event, point = null) {
        if (!event || editing || creating) return
        selectedKey = event.key
        details.active = true
        if (details.item) details.item.showFor(item, event, point)
    }
    function showMenu(anchor, occurrence, point = null) {
        if (creating || editing || actionPanel.item?.visible) return
        eventMenu.active = true
        eventMenu.item.showFor(anchor, point, occurrence, eventActions(occurrence))
    }
    // An event's actions after "Open event", as its menu and the palette show them: { id (the
    // invokeEventAction name), label, icon, response (Accept, Maybe, Decline), current, danger }.
    function eventActions(o) {
        const actions = [{id: "open", label: qsTr("Open event"), icon: "calendar"}]
        if (!o.cancelled && /^https:\/\/[^\s]+$/i.test(o.joinUrl ?? ""))
            actions.push({id: "join", label: o.meetingProvider ? qsTr("Join %1").arg(o.meetingProvider) : qsTr("Join meeting"), icon: "external"},
                         {id: "copy", label: qsTr("Copy meeting link"), icon: "copy"})
        if (o.editable)
            actions.push({id: "edit", label: o.recurringInstance ? qsTr("Edit this occurrence") : qsTr("Edit event"), icon: "pencil"})
        if (o.canRespond && !o.cancelled)
            actions.push(...[["accepted", qsTr("Accept"), "yes", "check"], ["tentative", qsTr("Maybe"), "maybe", "clock"], ["declined", qsTr("Decline"), "no", "x"]]
                .map(([id, label, response, icon]) => ({id, label, icon, response, current: o.response === response})))
        if ((o.editable || o.canRemove) && !o.cancelled)
            actions.push(o.editable ? {id: "delete", label: qsTr("Delete event"), icon: "trash", danger: true}
                                    : {id: "remove", label: qsTr("Remove from my calendar"), icon: "trash", danger: true})
        return actions
    }
    function invokeEventAction(action, anchor, point, occurrence) {
        if (!occurrence || creating || editing || actionPanel.item?.visible) return
        if (action === "open") { showDetails(anchor, occurrence, point); return }
        if (action === "copy" || action === "join") {
            if (occurrence.cancelled || !/^https:\/\/[^\s]+$/i.test(occurrence.joinUrl ?? "")) return
            details.active = true
            const card = details.item
            if (action === "copy") {
                card.copyMeeting(occurrence.joinUrl)
                actionToast.message = qsTr("Meeting link copied")
                actionToast.show()
            } else if (!card.launchMeeting(occurrence.joinUrl)) {
                showDetails(anchor, occurrence, point)
                card.joinFailed = true
            }
            return
        }
        if (occurrence.cancelled) return
        if (action === "remove" ? !occurrence.canRemove
            : action === "delete" || action === "edit" ? !occurrence.editable : !occurrence.canRespond) return
        if (action === "edit" && (!draftAvailable || hasRetainedDraft)) {
            if (details.item?.visible) { details.item.anchorItem = null; details.item.close() }
            if (hasRetainedDraft) resumeDraft()
            return
        }
        selectedKey = occurrence.key
        if (action === "edit") {
            eventEditor.active = true
            eventEditor.item.begin(occurrence, anchor, point)
        } else {
            actionPanel.active = true
            actionPanel.item.begin(anchor, point, occurrence, action)
        }
        // The card closes after the next one has taken the focus: a popup that still has the
        // focus when its exit fade ends gives it back to the item it came from (the block).
        if (details.item?.visible) {
            details.item.anchorItem = null
            details.item.close()
        }
    }
    function updateOpenCard() {
        const card = details.item
        if (!card?.opened || !selectedKey) return
        const event = visibleEvents.find(e => e.key === selectedKey)
        const anchor = card.anchorItem
        if (!event || !anchor || anchor.occurrence?.key !== selectedKey) {
            card.close()
            return
        }
        if (shownMode !== "month" && !event.allDay && range.front) {
            const grid = range.front.grid
            const pos = anchor.mapToItem(grid, 0, 0)
            if (pos.y + anchor.height < grid.contentY - grid.contentY || pos.y >= grid.height) {
                card.close()
                return
            }
        }
        card.event = event
        card.place()
    }
    function focusRelative(item, step) {
        const list = visibleEvents.slice().sort((a,b) => a.day - b.day || b.allDay - a.allDay || a.startMinute - b.startMinute)
        if (!list.length || !range.front) return
        const index = list.indexOf(item.occurrence)
        const next = list[(index + step + list.length) % list.length]
        const panel = range.front
        if (!next.allDay) {
            const top = next.startMinute / 60 * hourHeight
            if (top < panel.grid.contentY || top + hourHeight > panel.grid.contentY + panel.grid.height)
                panel.grid.contentY = Math.max(0, Math.min(panel.grid.contentHeight - panel.grid.height, top - hourHeight))
        }
        Qt.callLater(function() {
            panel.refresh("")
            panel.blockFor(next)?.forceActiveFocus(Qt.TabFocusReason)
        })
    }
    property var weekModel: liveModel
    CalendarWeekModel { id: liveModel }
    Connections {
        target: root.weekModel
        function onCalendarStatus(key, state, message) { sync.statusChanged(key, state, message) }
        function onRefreshFinished(key, start, state, message, retryAfterSeconds) {
            sync.refreshFinished(key, start, state, message, retryAfterSeconds)
        }
        function onOpenConsent(url) {
            root.consentUrl = url
            if (!root.openUrl(url)) {
                weekModel.cancelConsent()
                root.browserFailed = true
            }
        }
    }
    property bool browserFailed: false
    // Google's consent page while it waits, for "Open the browser again".
    property string consentUrl: ""
    // Opens a page in the browser; a test puts its own function here.
    property var openUrl: url => Qt.openUrlExternally(url)
    CalendarPalette { id: eventPalette; accounts: root.accounts; picks: root.week.picks ?? [] }
    // The calendar colors are made for the grounds of the theme in use; the account colors past
    // the four shaded ones (acct-5 … acct-12) color their accounts' calendars.
    readonly property var themeGrounds: [Theme.pageGround, Theme.surface, Theme.surfaceHover, Theme.calOffHours].map(String)
        .concat([Theme.accountColors.slice(4).map(String).join(" ")])
    onThemeGroundsChanged: if (ready) weekModel.setTheme?.(...themeGrounds)
    Component.onCompleted: {
        weekModel.setTheme?.(...themeGrounds)
        offlineMailAccounts = JSON.parse(MailService.offlineJson || "[]")
        ready = true
        request("refresh", true)
        readRetainedDraft()
    }
    property var offlineMailAccounts: []
    Connections {
        target: MailService
        function onAccountsJsonChanged() { root.reload() }
        function onCalendarAccountsJsonChanged() { root.reload() }
        function onOfflineJsonChanged() {
            const offline = JSON.parse(MailService.offlineJson || "[]")
            for (const account of root.scopedAccounts) {
                if (root.syncStates[account.key]?.state === "offline"
                        && root.offlineMailAccounts.includes(account.address) && !offline.includes(account.address))
                    root.refreshDue(account.key)
            }
            root.offlineMailAccounts = offline
        }
    }
    onActivePageChanged: {
        if (!ready || activePage) return
        if (details.item?.visible) details.item.close()
        if (!suspending && (quickCreate.item?.visible || eventEditor.item?.visible)) {
            if (embedded) drafts.suspend()
            else {
                if (quickCreate.item?.visible) quickCreate.item.close()
                if (eventEditor.item?.visible) eventEditor.item.close()
            }
        }
        if (eventMenu.item?.visible) eventMenu.item.close()
        if (actionPanel.item?.visible) actionPanel.item.close()
        if (navigationOpen) navigationOpen = false
        monthView.closeOverflow()
        cancelPicking()
    }
    onVisibleEventsChanged: if (selectedKey) Qt.callLater(updateOpenCard)
    readonly property bool editing: eventEditor.item?.visible ?? false
    readonly property bool calendarKeys: activePage && bookingView === "" && !workspaceMenuOpen && !navigationOpen && !commands.opened && !toolbar.search.input.activeFocus && !creating && !editing
        && !details.item?.visible && !actionPanel.item?.visible && !eventMenu.item?.visible && !monthView.overflowOpen && !pickingSlot

    // A key that auto-repeats makes every motion instant (calendar.md, Motion). Shortcut gives no
    // repeat flag: a second activation of the same key within about one repeat interval is one.
    property var lastKey: ({ name: "", at: 0 })
    function repeated(name) {
        const now = Date.now()
        const interval = 1000 / Math.max(1, Qt.styleHints.keyboardAutoRepeatRate || 30)
        const result = lastKey.name === name && now - lastKey.at < Math.max(60, interval * 1.6)
        lastKey = { name: name, at: now }
        return result
    }
    // The undo of "Use <Provider>'s", while its toast shows (only an undo toast has a key).
    KeyAction {
        action: "app.undo"
        enabled: root.activePage && conflictToast.visible && conflictToast.kbd !== ""
        onActivated: { conflictToast.actionClicked(); conflictToast.close() }
    }
    KeyAction { action: "workspace.shortcuts"; enabled: root.calendarKeys; onActivated: root.openShortcuts() }
    KeyAction { action: "workspace.toggleSidebar"; enabled: root.activePage && !root.workspaceMenuOpen && (root.calendarKeys || root.navigationOpen); onActivated: root.toggleNavigation() }
    Shortcut { sequence: "Escape"; enabled: root.navigationOpen && root.activePage && !root.workspaceMenuOpen; onActivated: root.closeNavigation() }
    KeyAction { action: "calendar.newEvent"; enabled: root.calendarKeys && !!root.defaultCalendar; onActivated: root.createOnDate(root.viewDate) }
    KeyAction { action: "calendar.dayView"; enabled: root.calendarKeys; onActivated: root.changeView("day", root.repeated(action), "shortcut") }
    KeyAction { action: "calendar.weekView"; enabled: root.calendarKeys; onActivated: root.changeView("week", root.repeated(action), "shortcut") }
    KeyAction { action: "calendar.monthView"; enabled: root.calendarKeys; onActivated: root.changeView("month", root.repeated(action), "shortcut") }
    KeyAction { action: "workspace.next"; enabled: root.calendarKeys; onActivated: root.stepRange(1, root.repeated(action)) }
    KeyAction { action: "workspace.previous"; enabled: root.calendarKeys; onActivated: root.stepRange(-1, root.repeated(action)) }
    KeyAction { action: "calendar.today"; enabled: root.calendarKeys; onActivated: root.goToday(root.repeated(action)) }
    KeyAction { action: "view.zoomIn"; enabled: root.calendarKeys; onActivated: zoom.keyboard(1) }
    KeyAction { action: "view.zoomOut"; enabled: root.calendarKeys; onActivated: zoom.keyboard(-1) }
    // The mouse's Back and Forward buttons and Back and Forward's keys go to the previous and next
    // range, as K and J and a committed swipe.
    KeyAction { action: "app.back"; enabled: root.calendarKeys; onActivated: root.stepRange(-1, root.repeated(action)) }
    KeyAction { action: "app.forward"; enabled: root.calendarKeys; onActivated: root.stepRange(1, root.repeated(action)) }
    TapHandler {
        acceptedButtons: Qt.BackButton | Qt.ForwardButton
        gesturePolicy: TapHandler.ReleaseWithinBounds
        enabled: root.activePage
        onTapped: (point, button) => root.stepRange(button === Qt.BackButton ? -1 : 1)
    }
    // Account n (from 1) in sidebar order, on or off: its calendars, or its onboarding (G 1 … G 9).
    Instantiator {
        model: 9
        delegate: KeyAction {
            required property int index
            action: "workspace.account" + (index + 1)
            enabled: root.calendarKeys && index < root.sidebarAccounts.length
            onActivated: root.chooseScope(root.sidebarAccounts[index].key)
        }
    }
    readonly property bool searchShown: toolbar.search.visible
    function focusSearch() { toolbar.search.input.forceActiveFocus() }
    KeyAction { action: "workspace.search"; enabled: root.calendarKeys && root.searchShown; onActivated: root.focusSearch() }

    component Block: CalendarEventBlock {
        id: entry
        selected: root.selectedKey === occurrence.key
        booked: root.bookingOf(occurrence) !== null
        past: !occurrence.allDay && occurrence.endMs <= root.clock.getTime()
        colors: eventPalette.eventColors(occurrence.tone, occurrence.shade, occurrence.calendarKey)
        timeLabel: root.rangeText(occurrence)
        onClicked: root.showDetails(entry, occurrence, Qt.point(pressX, pressY))
        TapHandler {
            acceptedButtons: Qt.RightButton
            onTapped: eventPoint => root.showMenu(entry, entry.occurrence, eventPoint.position)
        }
        Keys.onPressed: event => {
            if (event.key === Qt.Key_Menu || (event.key === Qt.Key_F10 && event.modifiers === Qt.ShiftModifier)) {
                root.showMenu(entry, occurrence)
                event.accepted = true
            } else if (event.key === Qt.Key_Delete && occurrence.editable) {
                root.invokeEventAction("delete", entry, null, occurrence)
                event.accepted = true
            }
        }
        Accessible.onPressAction: root.showDetails(entry, occurrence)
        Keys.onSpacePressed: root.showDetails(entry, occurrence)
        onHoveredChanged: {
            if (hovered && visible) root.tooltipAnchor = entry
            else if (root.tooltipAnchor === entry) root.tooltipAnchor = null
        }
        Keys.onLeftPressed: root.focusRelative(entry, -1)
        Keys.onUpPressed: root.focusRelative(entry, -1)
        Keys.onRightPressed: root.focusRelative(entry, 1)
        Keys.onDownPressed: root.focusRelative(entry, 1)
        Keys.onReturnPressed: root.showDetails(entry, occurrence)
        Keys.onEnterPressed: root.showDetails(entry, occurrence)
    }

    Rectangle { anchors.fill: parent; color: root.islands ? Theme.navGround : Theme.canvas }
    function activationReason() {
        return root.Window.window?.activeFocusItem?.visualFocus ? Qt.TabFocusReason : Qt.MouseFocusReason
    }
    component NavigationSidebar: CalendarWeekSidebar {
        paletteData: eventPalette; firstDay: root.firstDay; busyDays: root.busyDays
        today: root.today; rangeStart: root.addDays(root.band.start, root.band.first)
        focusDate: root.band.viewDate; viewMode: root.band.mode
        scope: root.scope; accounts: root.calendarAccounts; hiddenCalendars: root.hiddenCalendars
        offAccounts: root.offAccounts
        connectingKey: root.connectingKey
        noticeFor: key => root.noticeFor(key)
        offPulses: root.offPulses
        onConnectRequested: key => root.startConsent(root.accounts.find(a => a.key === key))
        onAddCaldavRequested: caldavDialog.openNew()
        sharedSelection: true
        openAccount: root.expandedAccount
        monthShown: root.navigationMonth
        onAccountExpanded: key => root.expandedAccount = key
        openGroups: root.openGroups
        onGroupsRequested: keys => root.openGroups = keys
        onMonthRequested: date => root.navigationMonth = date
        canCreate: !!root.defaultCalendar && root.draftAvailable
        onNewEventRequested: {
            root.closeNavigation()
            if (root.hasRetainedDraft) root.resumeDraft()
            else root.createOnDate(root.viewDate)
        }
        onDateRequested: date => { root.closeNavigation(root.activationReason()); root.selectDate(date) }
        onScopeRequested: key => { root.closeNavigation(root.activationReason()); root.chooseScope(key) }
        onCalendarToggled: key => root.toggleCalendar(key)
        onShowOnlyRequested: key => root.showOnly(key)
        onCalendarColorChosen: (key, choice) => root.weekModel.setCalendarColor(key, choice)
        bookingView: root.bookingView
        onBookingRequested: view => root.openBooking(view)
    }
    Item {
        id: content
        objectName: "calendarWorkspaceContent"
        anchors { fill: parent; leftMargin: root.contentLeft; topMargin: root.islandGap; rightMargin: root.islandGap; bottomMargin: root.islandGap }
        enabled: root.activePage && !root.navCover
        clip: true
        Rectangle { visible: root.islands; anchors.fill: parent; color: Theme.island }
        opacity: root.compact ? 1 - root.panelProgress * 0.15 : 1
        transform: Translate { x: root.compact ? 24 * root.panelProgress : 0 }
        Loader {
            id: bookingPane
            anchors.fill: parent
            active: root.bookingView === "bookings"
            visible: active
            focus: active
            sourceComponent: BookingList {
                openId: root.bookingToOpen
                openAction: root.bookingAction
                onClosed: root.closeBooking()
                onMessage: (text, icon) => { actionToast.message = text; actionToast.show() }
                onShareLinkCopied: { actionToast.message = qsTr("Link copied"); actionToast.show() }
            }
        }
        ColumnLayout {
            anchors.fill: parent; spacing: 0
            visible: root.bookingView === ""
            CalendarToolbar {
                id: toolbar
                compact: root.compact
                pageWidth: root.width
                gutter: range.gutter
                viewMode: root.viewMode
                titleMode: root.frame.mode
                title: root.frame.viewDate
                rangeStart: root.addDays(root.frame.start, root.frame.first)
                scopeName: root.scopeName
                canRefresh: weekModel.onlineMode && root.syncAccounts.length > 0
                refreshing: root.syncBusy
                onBackRequested: reason => root.toggleNavigation(reason)
                onTodayRequested: root.goToday()
                onStepRequested: step => root.stepRange(step)
                onViewRequested: mode => root.changeView(mode, false, "button")
                onScopeCleared: root.chooseScope("")
                onRefreshRequested: root.refreshDue("*")
            }
            CalendarNotices {
                Layout.fillWidth: true
                Layout.fillHeight: false
                recoveryNeeded: drafts.recoveryNeeded
                readFailed: drafts.readFailed
                retainedDraft: root.hasRetainedDraft
                // The setup page says itself that Google waits or did not allow access.
                accounts: root.setupShown ? root.notices.filter(a => a.connected) : root.notices
                noticeFor: key => root.noticeFor(key)
                meetFailed: root.meetFailed
                browserFailed: root.browserFailed
                onRetryRecovery: drafts.retryRecovery()
                onResumeDraft: root.resumeDraft()
                onCancelConsent: weekModel.cancelConsent()
                onConnectAccount: account => root.startConsent(account)
                onRetryAccount: key => root.refreshDue(key)
                onMeetDismissed: root.meetFailed = false
                onBrowserDismissed: root.browserFailed = false
            }
            Item {
                Layout.fillWidth: true
                Layout.fillHeight: true
                Item {
                    id: stage
                    anchors.fill: parent
                    visible: !root.setupShown
                    // After the setup's done: the week fades in 8 px up while the setup fades out.
                    transform: Translate { id: stageRise }
                    // Zoom (a pinch, Ctrl+wheel, Ctrl+= and Ctrl+-): month, week, day around the
                    // date under the pointer, then taller hours in the day view, and back.
                    Gestures.zoom: true
                    Gestures.onZoomBegan: center => zoom.begin(center, true)
                    Gestures.onZoomMoved: (scale, center) => zoom.follow(GestureMotion.zoomSteps(scale))
                    Gestures.onZoomEnded: velocity => zoom.release()
                    Gestures.onZoomStepped: (steps, center) => { zoom.begin(center, true); zoom.apply(steps); zoom.hide() }
                    ParallelAnimation {
                        id: stageEnter
                        PropertyAction { target: stage; property: "opacity"; value: 0 }
                        PropertyAction { target: stageRise; property: "y"; value: 8 }
                        SequentialAnimation {
                            PauseAnimation { duration: 100 * Theme.motionScale }
                            ParallelAnimation {
                                NumberAnimation {
                                    target: stage; property: "opacity"; to: 1; duration: 300 * Theme.motionScale
                                    easing.type: Easing.BezierSpline; easing.bezierCurve: Theme.easing.enter
                                }
                                NumberAnimation {
                                    target: stageRise; property: "y"; to: 0; duration: 300 * Theme.motionScale
                                    easing.type: Easing.BezierSpline; easing.bezierCurve: Theme.easing.enter
                                }
                            }
                        }
                    }
                    // While the fingers pinch, the place a zoom in goes to gets an accent outline and
                    // the rest dims; a zoom out dims it all. Only opacity follows the fingers: the shapes are
                    // placed once, when the pinch starts. A release past gesture-commit of a step
                    // changes the view (M5) or the hours; a strong pinch takes more steps.
                    Item {
                        id: zoom
                        anchors.fill: parent
                        z: 10
                        visible: false
                        property point at
                        property var date: null
                        property bool canIn: false
                        property bool canOut: false
                        property real steps: 0
                        property rect place: Qt.rect(0, 0, 0, 0)

                        // The zoom level: month 0, week 1, day 2, then the hour steps.
                        function level() {
                            return root.viewMode === "month" ? 0 : root.viewMode === "week" ? 1 : 2 + Math.round(range.hourZoom)
                        }
                        function begin(p, pointer) {
                            fadeOut.stop()
                            at = p
                            steps = 0
                            date = null
                            const mode = root.viewMode
                            if (pointer && mode === "month") {
                                const row = Math.max(0, Math.min(5, Math.floor((p.y - monthView.headerHeight) / monthView.unit)))
                                const col = Math.max(0, Math.min(6, Math.floor(p.x / (width / 7))))
                                date = root.addDays(root.frame.start, row * 7 + col)
                                place = Qt.rect(0, monthView.headerHeight + row * monthView.unit, width, monthView.unit)
                            } else if (pointer && mode === "week") {
                                const days = root.frame.days
                                const colWidth = (width - range.gutter) / days
                                const col = Math.max(0, Math.min(days - 1, Math.floor((p.x - range.gutter) / colWidth)))
                                date = root.addDays(root.frame.start, root.frame.first + col)
                                place = Qt.rect(range.gutter + col * colWidth, 0, colWidth, height)
                            } else if (mode === "day") {
                                place = Qt.rect(range.gutter, p.y - range.hourHeight / 2, width - range.gutter, range.hourHeight)
                            } else {
                                place = Qt.rect(0, 0, width, height)
                            }
                            canIn = level() < 2 + range.maxHourZoom
                            canOut = level() > 0
                            light.opacity = 0
                            shade.opacity = 0
                            opacity = 1
                            visible = pointer
                        }
                        function follow(s) {
                            steps = s
                            const k = Math.min(1, Math.abs(s))
                            light.opacity = s > 0 && canIn ? k : 0
                            shade.opacity = (s > 0 && canIn) || (s < 0 && canOut) ? k : 0
                        }
                        function release() {
                            apply(Math.sign(steps) * Math.floor(Math.abs(steps) + 1 - Theme.gesture.commit))
                            hide()
                        }
                        function hide() {
                            if (!visible) return
                            fadeOut.duration = Theme.fade(Theme.duration.exit)
                            fadeOut.start()
                        }
                        // `n` steps in (positive) or out from the level now.
                        function apply(n) {
                            const from = level()
                            const to = Math.max(0, Math.min(2 + range.maxHourZoom, from + n))
                            if (to === from) return
                            if (from >= 2 && to >= 2) {
                                range.zoomHours(to - from, at.y)
                                return
                            }
                            range.hourZoom = Math.max(0, to - 2)
                            if (to > from && date) root.viewDate = date
                            root.changeView(["month", "week", "day"][Math.min(2, to)], false, "gesture")
                        }
                        // The keyboard zooms around the date on the screen and the middle of the hours.
                        function keyboard(n) {
                            begin(Qt.point(width / 2, height / 2), false)
                            apply(n)
                        }

                        Rectangle {
                            id: light
                            x: zoom.place.x; y: zoom.place.y; width: zoom.place.width; height: zoom.place.height
                            radius: Theme.radiusMd
                            color: "transparent"
                            border.width: 2
                            border.color: Theme.accent
                            opacity: 0
                        }
                        // The dim: four parts around the place (all of it for a zoom out).
                        Item {
                            id: shade
                            anchors.fill: parent
                            opacity: 0
                            readonly property rect hole: zoom.steps > 0 ? zoom.place : Qt.rect(0, 0, 0, 0)
                            readonly property color tint: Qt.alpha(Theme.scrim, Theme.gesture.dim)
                            Rectangle { color: shade.tint; x: 0; y: 0; width: parent.width; height: shade.hole.y }
                            Rectangle { color: shade.tint; x: 0; y: shade.hole.y + shade.hole.height; width: parent.width; height: parent.height - y }
                            Rectangle { color: shade.tint; x: 0; y: shade.hole.y; width: shade.hole.x; height: shade.hole.height }
                            Rectangle { color: shade.tint; x: shade.hole.x + shade.hole.width; y: shade.hole.y; width: parent.width - x; height: shade.hole.height }
                        }
                        OpacityAnimator {
                            id: fadeOut
                            target: zoom
                            to: 0
                            easing.type: Easing.BezierSpline
                            easing.bezierCurve: Theme.easing.exit
                            onFinished: zoom.visible = false
                        }
                    }
                    CalendarRangeView {
                        id: range
                        anchors.fill: parent
                        eventDelegate: Component { Block {} }
                        today: root.today
                        nowMinute: root.nowMinute
                        gutter: root.width < 720 ? 45 : 64
                        timeText: minute => root.clockText(minute, true)
                        searchText: root.searchText
                        matches: e => root.matches(e)
                        canMove: e => root.canMove(e)
                        releaseTooltip: block => { if (root.tooltipAnchor === block) root.tooltipAnchor = null }
                        canCreate: !!root.defaultCalendar && root.draftAvailable && !root.creating && !root.editing
                        draftShown: root.creating && root.formAnchor === range.front?.slot
                        draftColumn: root.draftColumn
                        draftFirst: root.draftFirst
                        draftLast: root.draftLast
                        readonly property var choice: root.writableCalendars.find(c => c.value === quickCreate.item?.calendarKey) || root.defaultCalendar
                        draftColors: eventPalette.eventColors(choice?.account ?? 1, choice?.shade ?? 1, choice?.value)
                        draftTitle: quickCreate.item?.title || qsTr("New event")
                        neighbour: side => controller.neighbour(side)
                        onDraftStarted: (column, day, minute) => {
                            root.draftColumn = column
                            root.draftDay = day
                            root.draftFirst = minute
                            root.draftLast = Math.min(1440, minute + 60)
                        }
                        onDraftRange: (first, last) => { root.draftFirst = first; root.draftLast = last }
                        onDraftPicked: (slot, at) => root.openQuickCreate(slot, at)
                        onEventMoved: (occurrence, startMs, endMs) => root.moveEvent(occurrence, startMs, endMs)
                        onDaysRequested: (days, settled) => root.shiftDays(days, settled)
                        onRangesRequested: steps => root.stepRange(steps)
                        onContentYChanged: {
                            if (root.selectedKey) Qt.callLater(root.updateOpenCard)
                            if (root.creating && root.formAnchor === range.front?.slot) quickCreate.item.place()
                            if (root.editing) eventEditor.item.place()
                        }
                    }
                    // The month: weeks as rows on one vertical list (M1, M3). A vertical swipe follows
                    // the fingers and lands on a week row; a wheel notch moves one row; a sideways
                    // swipe or wheel slides the next or previous month in.
                    CalendarMonth {
                        id: monthView
                        anchors.fill: parent
                        visible: false
                        today: root.today
                        paletteData: eventPalette
                        firstDay: root.firstDay
                        matches: e => root.matches(e)
                        filterKey: root.searchText
                        block: start => controller.monthBlock(start)
                        aside: side => controller.monthFrame(side)
                        onSnapped: steps => root.shiftWeeks(steps, "adopt")
                        onAcrossSettled: side => root.stepRange(side, false, "adopt")
                        onOpenEvent: (anchor, event, point) => root.showDetails(anchor, event, point)
                        onMenuRequested: (anchor, event, point) => root.showMenu(anchor, event, point)
                        onDeleteRequested: (anchor, event) => root.invokeEventAction("delete", anchor, null, event)
                        onNewEvent: (date, anchor, point) => root.createOnDate(date, 540, anchor, point)
                        onOpenDay: date => root.openDay(date)

                        property bool sideways: false
                        property real swiped: 0
                        Gestures.swipe: Qt.Horizontal | Qt.Vertical
                        Gestures.onSwipeBegan: (dx, dy) => { sideways = dx !== 0; swiped = 0; swipeTo(dx, dy) }
                        Gestures.onSwipeMoved: (dx, dy) => swipeTo(dx, dy)
                        Gestures.onSwipeEnded: (vx, vy) => {
                            if (sideways) settleAcross(vx)
                            else snap(vy)
                        }
                        // Sideways: the next or previous month follows beside and slides into place.
                        Gestures.onWheelStepped: steps => slideAcross(steps < 0 ? 1 : -1)
                        function swipeTo(dx, dy) {
                            if (sideways) {
                                followAcross(dx)
                            } else {
                                follow(dy - swiped)
                                swiped = dy
                            }
                        }
                        property int notchRest: 0
                        WheelHandler {
                            acceptedDevices: PointerDevice.Mouse
                            target: null
                            onWheel: event => {
                                if (event.modifiers !== Qt.NoModifier || event.angleDelta.y === 0) { event.accepted = false; return }
                                monthView.notchRest += event.angleDelta.y
                                const rows = Math.trunc(monthView.notchRest / 120)
                                monthView.notchRest -= rows * 120
                                if (rows) root.shiftWeeks(-rows, "notch")
                            }
                        }
                    }
                    Label {
                        visible: weekModel.error !== ""
                        anchors.centerIn: parent; z: 3
                        style: Theme.text.body; color: Theme.fgMuted
                        text: weekModel.error
                    }
                }
                CalendarSetup {
                    id: setup
                    anchors.fill: parent
                    visible: root.setupShown || leaving
                    ground: root.islands ? Theme.island : Theme.canvas
                    online: weekModel.onlineMode
                    accounts: root.connectAccounts
                    alone: root.scope.startsWith("a:") && root.accounts.some(a => a.calendars.length > 0 && a.key !== root.scope)
                    authorizing: root.authorizing
                    connecting: sync.connecting
                    noticeFor: key => root.noticeFor(key)
                    syncStates: root.syncStates
                    calendarsAvailable: root.calendarsAvailable
                    calendarless: root.calendarless
                    scopedAccount: root.calendarlessScope
                    browserUrl: root.consentUrl
                    openUrl: root.openUrl
                    onAddAccountRequested: root.addAccountRequested()
                    onAddCaldavRequested: caldavDialog.openNew()
                    onShowAllRequested: root.chooseScope("")
                    onConnectRequested: (account, password) => root.startConsent(account, password)
                    onCancelRequested: weekModel.cancelConsent()
                    // Back from an account's app password: to Unified Calendar when the page is
                    // that account's own, else to the start of this page.
                    onBackRequested: key => root.scope ? root.chooseScope("") : sync.dismiss(key)
                    onScopeRequested: key => root.chooseScope(key)
                    onHandOff: {
                        stageEnter.restart()
                        if (root.firstConnect) root.offPulses++
                        root.firstConnect = false
                    }
                }
            }
        }
    }
    // Islands: the grid paints to its edges, so the chrome covers the island's corners: a frame
    // with a rounded inner edge, one rectangle instead of a layer mask.
    Item {
        visible: root.islands
        anchors.fill: content
        Rectangle {
            anchors { fill: parent; margins: -Theme.radiusMd }
            radius: Theme.radiusMd * 2
            color: "transparent"
            border.width: Theme.radiusMd
            border.color: Theme.navGround
        }
    }
    MouseArea {
        // Modeless cards live in the window overlay. Consume the first outside
        // content press here so it dismisses the card without creating a second one.
        anchors.fill: content
        enabled: root.embedded && root.activePage && (root.creating || root.editing) && !root.writingDraft
        visible: enabled
        acceptedButtons: Qt.LeftButton | Qt.RightButton
        onPressed: {
            const card = root.creating ? quickCreate.item : eventEditor.item
            if (card && !card.blockDismissal) card.close()
        }
    }
    // Medium windows: a click outside the floating panel closes it; nothing dims (S4).
    MouseArea {
        visible: !root.docked && !root.compact && root.navigationOpen
        anchors.fill: parent
        onClicked: root.closeNavigation(Qt.MouseFocusReason)
    }
    Item {
        id: navHost
        objectName: "calendarNavigationSurface"
        anchors { left: parent.left; top: parent.top; bottom: parent.bottom }
        // Wide: the panel slides out from under the rail (S3). Medium: it floats over the
        // calendar, 12 px from the rail edge and a fade (S4). Narrow: the first page (S10).
        width: root.docked ? dockMotion.visualWidth : root.compact ? root.width : Theme.sidebarWidth
        visible: root.docked ? dockMotion.visualWidth > 0 : root.panelProgress > 0
        enabled: root.activePage
        clip: root.docked
        Surface {
            visible: !root.docked && !root.compact
            anchors { fill: parent; topMargin: root.islands ? 6 : 0; bottomMargin: root.islands ? 6 : 0; rightMargin: root.islands ? 6 : 0 }
            transform: Translate { x: expandedNav.x }
            opacity: root.panelProgress
            level: Theme.shadow.popover
            radius: Theme.islands ? Theme.radiusMd : 0
            color: Theme.islands ? Theme.island : Theme.navGround
        }
        Loader {
            id: expandedNav
            anchors { top: parent.top; bottom: parent.bottom }
            width: root.compact ? root.width : Theme.sidebarWidth
            active: root.docked && root.sidebarExpanded || root.navigationOpen || navHost.visible
            enabled: root.navigationOpen || root.docked && root.sidebarExpanded
            opacity: root.docked ? 1 : root.panelProgress
            x: root.docked ? dockMotion.panelShift : (root.panelProgress - 1) * (root.compact ? 24 : 12)
            sourceComponent: NavigationSidebar { phoneRoot: root.compact }
        }
        Keys.onPressed: event => {
            if (!root.navCover || event.key !== Qt.Key_Tab && event.key !== Qt.Key_Backtab) return
            const focused = root.Window.window?.activeFocusItem
            if (!focused) return
            const forward = event.key === Qt.Key_Tab && !(event.modifiers & Qt.ShiftModifier)
            const next = focused.nextItemInFocusChain(forward)
            for (let ancestor = next; ancestor; ancestor = ancestor.parent)
                if (ancestor === navHost) return
            let candidate = next
            while (candidate && candidate !== focused) {
                if (candidate.visible && candidate.enabled && candidate.activeFocusOnTab) {
                    for (let ancestor = candidate; ancestor; ancestor = ancestor.parent) {
                        if (ancestor === navHost) {
                            candidate.forceActiveFocus(Qt.TabFocusReason)
                            event.accepted = true
                            return
                        }
                    }
                }
                candidate = candidate.nextItemInFocusChain(forward)
                if (candidate === next) break
            }
            event.accepted = true
        }
    }
    Tooltip {
        parent: root.tooltipAnchor ?? root
        visible: root.tooltipAnchor !== null && root.tooltipAnchor.visible && !root.tooltipAnchor.lifted && root.visible && !details.item?.opened
        text: root.tooltipAnchor?.Accessible.name ?? ""
    }
    Loader {
        id: details; active: false
        sourceComponent: EventDetailsCard {
            gravatar: root.gravatar
            bookingFor: event => root.bookingOf(event)
            onBookingRequested: (id, action) => { close(); root.openBooking("bookings", id, action) }
            onBookingDone: text => { actionToast.message = text; actionToast.show() }
            onEditRequested: occurrence => root.invokeEventAction("edit", anchorItem, anchorPoint, occurrence)
            onActionRequested: action => root.invokeEventAction(action, anchorItem, anchorPoint, event)
            onKeepRequested: root.chooseConflict(event, true)
            onUseProviderRequested: root.chooseConflict(event, false)
            onDismissed: if (!root.editing && !actionPanel.item?.visible) root.selectedKey = ""
        }
    }
    Toast { id: actionToast; parent: root }
    CaldavDialog {
        id: caldavDialog
        onConnected: (id, name, cals) => {
            root.reload()
            actionToast.message = cals.length === 1
                ? qsTr("Connected 1 calendar from %1").arg(name)
                : qsTr("Connected %1 calendars from %2").arg(cals.length).arg(name)
            actionToast.show()
        }
    }
    Toast {
        id: conflictToast
        parent: root
        property var onAct: null
        onActionClicked: if (onAct) onAct()
    }
    Loader {
        id: eventMenu; active: false
        sourceComponent: CalendarEventMenu {
            onChosen: (action, anchor, point, occurrence) => root.invokeEventAction(action, anchor, point, occurrence)
        }
    }
    Loader {
        id: actionPanel; active: false
        sourceComponent: CalendarEventAction {
            model: root.weekModel
            onCompleted: message => { actionToast.message = message; actionToast.show() }
            onClosed: root.selectedKey = ""
        }
    }
    Loader {
        id: eventEditor; active: false
        sourceComponent: CalendarEventEditor {
            model: root.weekModel; retainOnOutside: root.embedded
            ownAddress: root.accounts.find(a => a.key === "a:" + occurrence?.accountId)?.address ?? ""
            onClosed: { root.selectedKey = ""; drafts.formClosed() }
        }
    }
    Loader {
        id: quickCreate; active: false
        sourceComponent: CalendarQuickCreate {
            retainOnOutside: root.embedded
            anchorItem: root.formAnchor
            choices: root.writableCalendars
            day: root.draftDay; firstMinute: root.draftFirst; lastMinute: root.draftLast
            calendarKey: ""; formatClock: root.clockText
            onTimeEdited: (first, last) => { root.draftFirst = first; root.draftLast = last }
            onSaveRequested: (cal, title, start, end, id, guests, meet, recurrence) => {
                root.writeKinds.set(id, "create")
                if (recurrence) weekModel.createRecurringEvent(cal, title, start, end, id, guests, meet, recurrence)
                else weekModel.createEvent(cal, title, start, end, id, guests, meet)
            }
            onSaveAllDayRequested: (cal, title, startDate, endDate, id, guests, meet, recurrence) => {
                root.writeKinds.set(id, "create")
                weekModel.createAllDayEvent(cal, title, startDate, endDate, id, guests, meet, recurrence)
            }
            onCancelConsentRequested: weekModel.cancelConsent()
            onDismissed: {
                if (root.activePage && !root.suspending) {
                    const anchor = root.formAnchor
                    if (anchor === range.front?.slot) range.front.slotInput.forceActiveFocus(Qt.PopupFocusReason)
                    else if (anchor?.visible) anchor.forceActiveFocus(Qt.PopupFocusReason)
                }
                root.formAnchor = null
                drafts.formClosed()
            }
        }
    }
    Connections {
        target: root.weekModel
        ignoreUnknownSignals: true
        function onWriteConsentChanged(requestId, waiting) {
            if (quickCreate.item?.requestId === requestId) quickCreate.item.waitingForGoogle = waiting
        }
        function onMeetCreationFailed() { root.meetFailed = true }
        function onEventCreated(requestId, error, uncertain) {
            drafts.eventFinished(requestId,error,uncertain)
            quickCreate.item?.finish(requestId, error, uncertain)
            // What the write changed decides how the grid shows it (M11, M12, M14).
            const panel = actionPanel.item
            const kind = root.writeKinds.get(requestId)
                ?? (panel?.requestId === requestId && (panel.deleting || panel.removing) ? "delete" : "move")
            root.writeKinds.set(requestId, kind)
            if (!error) {
                root.reload(kind)
            } else if (kind === "move" && range.settleKey) {
                // A drop the server refused goes back to its place.
                actionToast.message = error
                actionToast.show()
                root.reload("move")
            }
        }
        // The queue refused a change, or the server's version won: the model loads the range
        // again, and the events glide back or to the server's place.
        function onEventActionFailed(requestId, message) { root.queueAnswered(requestId, message) }
        function onEventChangedElsewhere(requestId, message) { root.queueAnswered(requestId, message) }
        function onConflictChoice(requestId, state, message) { root.conflictChoice(requestId, state, message) }
        function onConflictFound(calendar, uid) {
            root.foundConflicts = root.foundConflicts.concat([{ calendar: calendar, uid: uid }])
        }
    }
}
