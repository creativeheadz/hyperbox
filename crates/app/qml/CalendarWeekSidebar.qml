import QtQuick
import QtQuick.Layouts
import QtQuick.Templates as T
import Hyperbox.Ui

Rectangle {
    id: side
    objectName: "calendarWeekSidebar"
    required property date rangeStart
    required property date focusDate
    required property string viewMode
    required property date today
    required property var busyDays
    // The accounts with their calendars on, and the accounts whose calendar is off (an off row
    // each, after the groups; artboard CalendarTurnOn "partial").
    required property var accounts
    property var offAccounts: []
    // The off account that connects now (its row shows a spinner).
    property string connectingKey: ""
    // An account's connection notice ({ state }): "noCalendar" makes its row say so.
    property var noticeFor: key => ({})
    // Each increase pulses the off rows twice (after the first calendar connects).
    property int offPulses: 0
    required property string scope
    required property var hiddenCalendars
    required property var paletteData
    required property int firstDay
    property bool phoneRoot: false
    // One account only (sidebar.md S8, CalendarList `single`): its calendars are the list, with no
    // Unified Calendar, no "Accounts" label and no account row.
    readonly property bool single: accounts.length === 1 && offAccounts.length === 0
    property bool canCreate: false
    // No calendar at all yet (artboard CalendarTurnOn "none"): no calendar count and no Booking,
    // which needs a calendar.
    readonly property bool hasCalendar: accounts.some(a => a.calendars.length > 0)
    signal newEventRequested()
    // Booking (booking.md "Entry points"): the page to open ("setup", "bookings", "new",
    // "et:<id>"), and the open one.
    signal bookingRequested(string view)
    property string bookingView: ""
    signal backRequested()
    signal moreRequested(Item anchor)
    signal toggleRequested(int reason)
    signal calendarRequested(int reason)
    function focusDestination(reason = Qt.TabFocusReason) { create.forceActiveFocus(reason) }
    signal accountExpanded(string key)
    signal monthRequested(date value)
    property bool sharedSelection: false
    function selectMonth(value) {
        if (!sharedSelection) monthShown = value
        monthRequested(value)
    }
    function expandAccount(key) {
        if (!sharedSelection) openAccount = key
        accountExpanded(key)
    }
    property string openAccount: accounts.length ? accounts[0].key : ""
    property date monthShown: new Date(focusDate.getFullYear(), focusDate.getMonth(), 1, 12)
    property date keyboardDate: focusDate
    function followDate() {
        selectMonth(new Date(focusDate.getFullYear(), focusDate.getMonth(), 1, 12))
        keyboardDate = focusDate
    }
    onFocusDateChanged: followDate()
    onViewModeChanged: followDate()
    function dayNumber(date) { return Date.UTC(date.getFullYear(), date.getMonth(), date.getDate()) / 86400000 }
    readonly property real rangeDay: dayNumber(rangeStart)
    readonly property real selectedDay: dayNumber(focusDate)
    function focusDay(value) {
        keyboardDate = value
        if (value.getMonth() !== monthShown.getMonth() || value.getFullYear() !== monthShown.getFullYear())
            selectMonth(new Date(value.getFullYear(), value.getMonth(), 1, 12))
        miniMonth.focusDay(value)
    }
    signal mailRequested(int reason)
    signal settingsRequested(int reason)
    signal dateRequested(date date)
    signal scopeRequested(string key)
    // The selected off row was clicked again: its Connect.
    signal connectRequested(string key)
    signal addCaldavRequested()
    signal calendarToggled(string key)
    signal showOnlyRequested(string key)
    // The person's color for a calendar: "server", "account" or a hue index (CalendarColorMenu).
    signal calendarColorChosen(string key, string choice)
    // The calendar whose menu or color menu is open, its account and the button that opened it.
    property var menuCalendar: null
    property var menuAccount: null
    property Item menuOpener: null
    // A chosen color reads the range again, which makes new rows: the new "more" button of this
    // calendar takes the focus back.
    property string refocusKey: ""
    readonly property alias calendarMenu: calendarMenu
    readonly property alias colorMenu: colorMenu
    function openCalendarMenu(row, opener, account, calendar, keyboard) {
        refocusKey = ""
        menuCalendar = calendar
        menuAccount = account
        menuOpener = opener
        // .hb-callist__pop: 4px under the row, 24px from the start of its fill.
        calendarMenu.popup(row, 24, row.height + 4)
        if (keyboard) calendarMenu.makeCurrent(calendarMenu.navigable()[0])
    }
    // "Color" opens the color menu in the place of the calendar menu.
    function openColorMenu() {
        colorMenu.parent = calendarMenu.parent
        colorMenu.x = calendarMenu.x
        colorMenu.y = calendarMenu.parent.height + 4
        colorMenu.open()
    }
    color: Theme.navGround
    Rectangle {
        visible: side.island
        anchors { fill: parent; topMargin: side.islandGap; bottomMargin: side.islandGap; rightMargin: side.islandGap }
        radius: Theme.radiusMd
        color: Theme.island
    }
    Rectangle { visible: !side.island && !side.phoneRoot; anchors { right: parent.right; top: parent.top; bottom: parent.bottom } width: 1; color: Theme.line }
    function moveMonth(step) {
        selectMonth(new Date(monthShown.getFullYear(), monthShown.getMonth() + step, 1, 12))
        keyboardDate = monthShown
    }
    component NavRow: T.AbstractButton {
        id: nav
        property bool selected
        // No fill of its own: the calendar row draws it across the check and the name.
        property bool flat
        property int indent: 8
        Layout.fillWidth: true
        Layout.preferredHeight: 31
        hoverEnabled: true
        leftPadding: indent
        rightPadding: 9
        Accessible.name: text
        background: Rectangle {
            radius: Theme.radiusMd
            color: nav.flat ? "transparent" : nav.down ? side.fillPressed : nav.selected ? side.fillSelected
                 : nav.hovered ? side.fillHover : "transparent"
            FocusRing { visible: nav.visualFocus; radius: parent.radius }
        }
        contentItem: Label {
            style: nav.selected ? Theme.text.label : Theme.text.row
            color: nav.selected ? Theme.fg : Theme.fgMuted
            text: nav.text
            elide: Text.ElideRight
            verticalAlignment: Text.AlignVCenter
        }
    }
    // The calendar panel beside the app rail (sidebar.md direction B; artboards on the Sidebar page):
    // the header names the account choice, then New event, the month, and the calendars: all
    // accounts in groups that open and close, or the chosen account's calendars.
    readonly property var scopeAccount: accounts.find(a => a.key === scope || a.calendars.some(c => c.key === scope)) ?? null
    readonly property var panelAccount: single ? accounts[0] : scopeAccount
    // Accounts whose group is open (all accounts); every group is closed at first. The page keeps
    // the list (`sharedSelection`) and stores it.
    property var openGroups: []
    signal groupsRequested(var keys)
    function setGroups(keys) {
        if (!sharedSelection) openGroups = keys
        groupsRequested(keys)
    }
    readonly property bool island: Theme.islands
    readonly property int islandGap: island ? 6 : 0
    // On the island the rows take the island's surface fills, else the chrome's.
    readonly property color fillHover: island ? Theme.surfaceHover : Theme.navHover
    readonly property color fillSelected: island ? Theme.surfaceSelected : Theme.navSelected
    readonly property color fillPressed: island ? Theme.surfacePressed : Theme.navPressed

    // One calendar: its check in its color, its name, and its menu on hover. The row's fill spans
    // the check and the name, as the CalendarList row: hover, pressed, selected and an open menu.
    component CalendarRow: Rectangle {
        id: calendarRow
        required property var modelData
        required property var accountData
        // In a group: 12 px in from the head.
        property int indent: 9
        readonly property bool menuOpen: side.menuCalendar?.key === modelData.key
            && (calendarMenu.visible || colorMenu.visible)
        Layout.fillWidth: true
        implicitHeight: rowContent.implicitHeight
        radius: Theme.radiusMd
        color: calendarName.down ? side.fillPressed : calendarName.selected ? side.fillSelected
             : rowHover.hovered || menuOpen ? side.fillHover : "transparent"
        HoverHandler { id: rowHover }
        RowLayout {
            id: rowContent
            anchors { left: parent.left; right: parent.right; leftMargin: calendarRow.indent }
            spacing: 3
            // The calendar's color: its server color or the person's pick, else the account shade.
            Checkbox {
                id: visibilityCheck
                checked: !side.hiddenCalendars.includes(calendarRow.modelData.key)
                text: qsTr("Show %1 in the calendar").arg(calendarRow.modelData.name)
                readonly property var shade: side.paletteData.eventColors(calendarRow.accountData.tone, calendarRow.modelData.shade, calendarRow.modelData.key)
                background: Rectangle {
                    implicitWidth: 13; implicitHeight: 13; radius: Theme.radiusXs
                    color: visibilityCheck.checked ? visibilityCheck.shade.bar : "transparent"
                    border.width: 1.5; border.color: visibilityCheck.shade.bar
                    Behavior on color { ColorAnimation { duration: Theme.duration.fast * Theme.motionScale } }
                    FocusRing { visible: visibilityCheck.visualFocus; radius: parent.radius }
                }
                contentItem: Icon {
                    name: "check"; size: 10; stroke: 3
                    opacity: visibilityCheck.checked ? 1 : 0
                    Behavior on opacity { NumberAnimation { duration: Theme.duration.fast * Theme.motionScale } }
                    color: visibilityCheck.shade.onBar
                }
                onClicked: side.calendarToggled(calendarRow.modelData.key)
            }
            NavRow {
                id: calendarName
                indent: 4
                // Room for the more button, so nothing moves when it shows.
                rightPadding: 30
                flat: true
                text: calendarRow.modelData.name
                selected: side.scope === calendarRow.modelData.key
                onClicked: side.scopeRequested(calendarRow.modelData.key)
                Keys.onPressed: event => {
                    if (event.key === Qt.Key_Menu || (event.key === Qt.Key_F10 && event.modifiers & Qt.ShiftModifier)) {
                        side.openCalendarMenu(calendarRow, calendarName, calendarRow.accountData, calendarRow.modelData, true)
                        event.accepted = true
                    }
                }
                IconButton {
                    id: calendarMore
                    onNav: !side.island
                    objectName: "calendarMore"
                    anchors { right: parent.right; rightMargin: 2; verticalCenter: parent.verticalCenter }
                    size: "sm"; icon.name: "more"; text: qsTr("Calendar options")
                    active: calendarRow.menuOpen
                    opacity: rowHover.hovered || visualFocus || calendarName.visualFocus || calendarRow.menuOpen ? 1 : 0
                    onClicked: side.openCalendarMenu(calendarRow, calendarMore, calendarRow.accountData, calendarRow.modelData, false)
                    Component.onCompleted: if (side.refocusKey === calendarRow.modelData.key) {
                        side.refocusKey = ""
                        forceActiveFocus(Qt.TabFocusReason)
                    }
                }
            }
        }
    }
    component CalendarRows: ColumnLayout {
        id: rowsOf
        required property var accountData
        property int indent: 9
        spacing: 0
        Repeater {
            model: rowsOf.accountData.calendars
            delegate: CalendarRow { accountData: rowsOf.accountData; indent: rowsOf.indent }
        }
    }

    ColumnLayout {
        anchors { fill: parent; topMargin: side.islandGap; bottomMargin: side.islandGap; rightMargin: side.islandGap }
        spacing: 0
        // "All accounts" and how many calendars, or the account and its address.
        ColumnLayout {
            Layout.fillWidth: true
            Layout.leftMargin: 18; Layout.rightMargin: 18
            Layout.topMargin: 14
            spacing: 0
            RowLayout {
                Layout.fillWidth: true
                spacing: 8
                AccountMark { visible: side.panelAccount !== null && !side.single; tone: side.panelAccount?.tone ?? 1 }
                Label {
                    Layout.fillWidth: true
                    style: Theme.text.subtitle
                    elide: Text.ElideRight
                    text: side.panelAccount ? side.panelAccount.name : qsTr("All accounts")
                }
            }
            Label {
                objectName: "calendarCount"
                visible: side.panelAccount !== null || side.hasCalendar
                Layout.fillWidth: true
                style: Theme.text.caption
                color: Theme.fgSubtle
                elide: Text.ElideRight
                readonly property int count: (side.panelAccount ? [side.panelAccount] : side.accounts).reduce((n, a) => n + a.calendars.length, 0)
                text: side.panelAccount?.address ?? (count === 1 ? qsTr("1 calendar") : qsTr("%1 calendars").arg(count))
            }
        }
        Button {
            id: create
            objectName: "calendarSidebarCreate"
            Layout.fillWidth: true
            Layout.preferredHeight: 32
            Layout.leftMargin: 8; Layout.rightMargin: 8
            Layout.topMargin: 10
            Layout.bottomMargin: 2
            enabled: side.canCreate
            variant: "primary"; leading: true
            icon.name: "plus"; text: qsTr("New event")
            // Off with no calendar to write to: the tooltip says why.
            tooltip: side.canCreate || side.accounts.length ? qsTr("New event")
                : side.offAccounts.length ? qsTr("Connect a calendar first")
                : qsTr("Add an account that has a calendar first")
            kbd: Keymap.hint("calendar.newEvent")
            onClicked: side.newEventRequested()
        }
        ColumnLayout {
            Layout.fillWidth: true; Layout.fillHeight: true
            Layout.leftMargin: 8
            Layout.rightMargin: 8
            spacing: 2
            RowLayout {
                Layout.fillWidth: true
                Layout.topMargin: 12
                Layout.leftMargin: 9
                CrossFadeLabel {
                    Layout.fillWidth: true; style: Theme.text.label
                    text: Format.locale.toString(side.monthShown, "MMMM yyyy")
                    elide: Text.ElideRight
                }
                IconButton { onNav: !side.island; size: "sm"; text: qsTr("Previous month"); icon.name: "chevron-left"; onClicked: side.moveMonth(-1) }
                IconButton { onNav: !side.island; size: "sm"; text: qsTr("Next month"); icon.name: "chevron-right"; onClicked: side.moveMonth(1) }
            }
            CalendarMiniMonth {
                id: miniMonth
                Layout.fillWidth: true
                month: side.monthShown
                today: side.today
                firstDay: side.firstDay
                keyboardDate: side.keyboardDate
                within: (date, day) => side.viewMode === "day" ? day === side.selectedDay
                    : side.viewMode === "month" ? date.getFullYear() === side.focusDate.getFullYear() && date.getMonth() === side.focusDate.getMonth()
                    : day - side.rangeDay >= 0 && day - side.rangeDay < 7
                busy: (date, day) => side.busyDays[day - side.rangeDay] ?? 0
                onKeyboardMoved: value => side.focusDay(value)
                onMonthStepped: step => side.moveMonth(step)
                onDateClicked: value => { side.keyboardDate = value; side.dateRequested(value) }
            }
            // Show the Calendars heading when accounts exist; CalendarSetup offers CalDAV when empty.
            RowLayout {
                visible: side.accounts.length > 0 || side.offAccounts.length > 0
                Layout.fillWidth: true
                Layout.topMargin: 12
                Layout.leftMargin: 9
                Layout.rightMargin: 2
                Layout.bottomMargin: 2
                spacing: 4
                Label {
                    id: calendarListLabel
                    objectName: "calendarListLabel"
                    Layout.fillWidth: true
                    text: qsTr("Calendars")
                    style: Theme.text.labelSm
                    color: Theme.fgSubtle
                }
                IconButton {
                    objectName: "addCaldavSidebarButton"
                    onNav: !side.island
                    size: "sm"
                    icon.name: "plus"
                    text: qsTr("Add CalDAV calendar")
                    onClicked: side.addCaldavRequested()
                }
            }
            Flickable {
                id: accountsScroll
                Layout.fillHeight: true; Layout.fillWidth: true
                clip: true
                contentHeight: accountsColumn.implicitHeight
                boundsBehavior: Flickable.StopAtBounds
                // The fade at the bottom edge of a cut list, as the mail panel's.
                Rectangle {
                    id: fadeEdge
                    parent: accountsScroll
                    visible: accountsScroll.contentHeight > accountsScroll.height && !accountsScroll.atYEnd
                    anchors { left: parent.left; right: parent.right; bottom: parent.bottom }
                    height: 24
                    z: 1
                    readonly property color ground: side.island ? Theme.island : Theme.navGround
                    gradient: Gradient {
                        GradientStop { position: 0; color: Qt.alpha(fadeEdge.ground, 0) }
                        GradientStop { position: 1; color: fadeEdge.ground }
                    }
                }
                ColumnLayout {
                    id: accountsColumn
                    width: parent.width; spacing: 1
                    CalendarRows {
                        visible: side.panelAccount !== null
                        Layout.fillWidth: true
                        accountData: side.panelAccount ?? { calendars: [] }
                    }
                    Repeater {
                        id: groups
                        model: side.panelAccount ? [] : side.accounts
                        SidebarGroup {
                            id: account
                            required property var modelData
                            required property int index
                            previous: index > 0 ? groups.itemAt(index - 1) : null
                            flickable: accountsScroll
                            onIsland: side.island
                            animate: side.visible
                            text: account.modelData.name
                            tone: account.modelData.tone
                            open: side.openGroups.includes(modelData.key)
                            readonly property int shown: modelData.calendars.filter(c => !side.hiddenCalendars.includes(c.key)).length
                            tip: qsTr("%1: %2 of %3 calendars shown").arg(modelData.name).arg(shown).arg(modelData.calendars.length)
                            swatches: modelData.calendars.map(c => ({
                                color: side.paletteData.eventColors(modelData.tone, c.shade, c.key).bar,
                                on: !side.hiddenCalendars.includes(c.key)
                            }))
                            onToggled: (open, all) => {
                                const keys = all ? side.accounts.map(a => a.key) : [modelData.key]
                                side.setGroups(open ? side.openGroups.concat(keys.filter(k => !side.openGroups.includes(k)))
                                                    : side.openGroups.filter(k => !keys.includes(k)))
                            }
                            sourceComponent: CalendarRows { accountData: account.modelData; indent: 21 }
                        }
                    }
                    // The accounts whose calendar is off, under the groups: they move with the
                    // last group. A count model, so a new account list keeps a running pulse.
                    ColumnLayout {
                        id: offRows
                        visible: !side.panelAccount
                        Layout.fillWidth: true
                        spacing: 1
                        readonly property Item last: groups.count > 0 ? groups.itemAt(groups.count - 1) : null
                        transform: Translate { y: -(offRows.last ? offRows.last.lift + offRows.last.gap : 0) }
                        Repeater {
                            model: side.panelAccount ? 0 : side.offAccounts.length
                            CalendarAccountOff {
                                id: offRow
                                required property int index
                                readonly property var account: side.offAccounts[index] ?? { key: "", name: "", tone: 1 }
                                readonly property int number: side.accounts.length + index + 1
                                objectName: "calendarAccountOff"
                                onIsland: side.island
                                text: account.name
                                tone: account.tone
                                selected: side.scope === account.key
                                busy: side.connectingKey === account.key
                                missing: side.noticeFor(account.key).state === "noCalendar"
                                kbd: number <= 9 ? Keymap.hint("workspace.account" + number) : ""
                                onClicked: {
                                    if (selected && !missing && !busy) side.connectRequested(account.key)
                                    else side.scopeRequested(account.key)
                                }
                                Connections {
                                    target: side
                                    function onOffPulsesChanged() { offRow.pulse() }
                                }
                            }
                        }
                    }
                }
                WheelScroller { flickable: parent }
            }
            // At the panel's foot (.pn__book: margin-top auto). It comes back under the list, so
            // nothing above it moves; it fades in.
            BookingPanel {
                visible: side.hasCalendar
                opacity: visible ? 1 : 0
                Behavior on opacity { OpacityAnimator { duration: Theme.fade(Theme.duration.fast) } }
                Layout.fillWidth: true
                Layout.bottomMargin: 8
                current: side.bookingView === "bookings"
                onIsland: side.island
                onSetupRequested: side.bookingRequested("setup")
                onBookingsRequested: side.bookingRequested("bookings")
            }
        }
    }

    // The calendar menu (CalendarList). Reminders and calendar settings are not in the app yet.
    Menu {
        id: calendarMenu
        cardWidth: 200
        onClosed: if (!colorMenu.visible) side.menuOpener?.forceActiveFocus()
        MenuItem {
            objectName: "calendarMenuShowOnly"
            text: qsTr("Show only this"); icon.name: "eye"
            onTriggered: side.showOnlyRequested(side.menuCalendar.key)
        }
        MenuItem {
            objectName: "calendarMenuColor"
            text: qsTr("Color"); icon.name: "droplet"
            onTriggered: side.openColorMenu()
        }
    }
    CalendarColorMenu {
        id: colorMenu
        objectName: "calendarColorMenu"
        calendarName: side.menuCalendar?.name ?? ""
        provider: side.menuAccount?.provider ?? ""
        server: side.menuCalendar?.server ?? ""
        pick: side.menuCalendar?.pick ?? null
        accountColor: side.paletteData.eventColors(side.menuAccount?.tone ?? 1, side.menuCalendar?.shade ?? 1, "").bar
        picks: side.paletteData.picks
        onColorChosen: choice => {
            side.refocusKey = side.menuCalendar.key
            side.calendarColorChosen(side.menuCalendar.key, choice)
        }
        onClosed: side.menuOpener?.forceActiveFocus()
    }
}
