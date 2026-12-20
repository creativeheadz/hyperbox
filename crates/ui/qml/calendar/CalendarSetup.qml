import QtQuick
import QtQuick.Layouts
import Hyperbox.Ui

// The calendar page with no calendar yet (artboard CalendarOnboard): the onboarding scene, a
// title, one line and one centered action. One Google account: Connect Google Calendar. One
// CalDAV account: Connect calendar (it signs in with the mail password). More: a row for each
// account. `alone`: the person picked one account whose calendar is off while others are on
// (artboard CalendarTurnOn "partial"); the page names it. The phase follows the connection: start,
// waiting (Google's page is open in the browser), connecting (CalDAV), password (the mail password
// did not open the calendar: an app password field), none (no calendar found), failed, denied,
// wrongAccount (Google's page signed in with another account: the page names it and the account's
// own), offline. No account here can have a calendar (only Proton, say): the scene rests, the line names
// the providers and the action adds another account (artboard CalendarTurnOn "none"). The page
// scoped to such an account while other accounts have calendars says so and goes back to them
// (CalendarTurnOn partial "proton"). After an account connects it holds the page through syncing
// and done, then `handOff` shows the week while the column fades out.
// As in the account setup, a step change cross-fades the words and what follows them (`stepKey`);
// the scene follows the phase and stays. While the browser is open, a link opens Google's page
// again; the app password step has the provider's settings page as a link under the field.
OnboardPage {
    id: setup

    property bool online: true
    // Accounts whose calendar is not connected: { key, name, address, tone, google, caldav,
    // service (the provider's name), passwordHelp (its app password page, or null) }.
    property var accounts: []
    // One account the person picked while other calendars are on.
    property bool alone: false
    // The account whose Google consent is open, or "".
    property string authorizing: ""
    // The account whose CalDAV calendar connects now, or "".
    property string connecting: ""
    // An account's connection notice: { state, message } (CalendarSync.consent).
    property var noticeFor: key => ({})
    // Each account's sync: { syncing, state } (CalendarSync.states).
    property var syncStates: ({})
    property bool calendarsAvailable: false
    // The providers, by name, of the accounts that cannot have a calendar ("Proton").
    property var calendarless: []
    // The one account in scope when it has no calendar and no way to turn one on while other
    // accounts have calendars: { name, provider, calendarless }, else null.
    property var scopedAccount: null
    // The color behind the page: the scene's opening has it.
    property color ground: Theme.pageGround
    // Google's sign-in page while the browser is open, to open it again.
    property string browserUrl: ""
    // Opens a page in the browser; a test puts its own function here.
    property var openUrl: url => Qt.openUrlExternally(url)
    // Connect the account's calendar; `password` is a CalDAV app password, else "".
    signal connectRequested(var account, string password)
    signal cancelRequested()
    // Back from the app password step of this account.
    signal backRequested(string key)
    signal addAccountRequested()
    signal addCaldavRequested()
    // Back to Unified Calendar, from an account with no calendar.
    signal showAllRequested()
    // The person picks one account (a row that needs its own app password).
    signal scopeRequested(string key)
    // The week takes the page: done has played, or there was nothing to play.
    signal handOff()

    // The account that connected from this page, and the hold it keeps: "", syncing or done.
    property var connected: null
    property string hold: ""
    readonly property bool holding: hold !== "" && !leaving
    // The account the page holds for, until the week takes the page (no step between).
    property string keeping: ""
    // The list keeps its form and order while the page holds: the connected account stays in it.
    property var keptAccounts: []
    readonly property var rowAccounts: hold !== "" ? keptAccounts : accounts
    readonly property bool many: rowAccounts.length > 1
    readonly property string deniedKey: accounts.find(a => noticeFor(a.key).state === "consentFailed")?.key ?? ""
    // The account whose consent chose another Google account, and that account's address.
    readonly property var wrongAccount: accounts.find(a => noticeFor(a.key).state === "wrongAccount") ?? null
    readonly property string chosenAddress: wrongAccount ? noticeFor(wrongAccount.key).message ?? "" : ""
    // The one account of the page (no list), and how its connection stands.
    readonly property var account: many ? null : rowAccounts[0] ?? null
    readonly property string notice: account ? noticeFor(account.key).state ?? "" : ""
    readonly property bool caldav: !!account && !account.google && !!account.caldav
    // The provider by name ("Fastmail"), else the account's name.
    readonly property string provider: account ? account.service || account.name : ""
    readonly property string phase: hold !== "" ? hold
        : authorizing !== "" ? "waiting"
        : connecting !== "" ? "connecting"
        : notice === "password" ? "password"
        : notice === "noCalendar" ? "none"
        : notice === "connectFailed" ? "failed"
        : wrongAccount ? "wrongAccount"
        : deniedKey !== "" ? "denied"
        : !online ? "offline"
        : "start"
    // No account to connect: offline or not, the page offers another account.
    readonly property bool empty: hold === "" && accounts.length === 0

    // A change of this key cross-fades the step. Everything else (a row's state, a field error)
    // changes in place.
    readonly property string stepKey: empty ? (scopedAccount ? "scoped" : "empty") : (many ? "many/" : "") + phase
    // What is on show: the last step until its fade-out ends, then the new one. The words keep up
    // with the step on show.
    property var shown: ({})
    readonly property var shownWords: shown.key === stepKey ? words : shown.words ?? ["", ""]
    readonly property bool settled: shown.key === stepKey && !stepFading
    onStepKeyChanged: if (visible) changeStep(); else Qt.callLater(show)
    onStepSwapped: show()
    Component.onCompleted: show()
    function show() {
        shown = { key: stepKey, phase: phase, many: many, empty: empty, scoped: !!scopedAccount, words: words }
        contentY = 0
        if (phase === "password") Qt.callLater(() => password.input.forceActiveFocus())
    }
    // A typed password belongs to one account and one try.
    readonly property string accountKey: account?.key ?? ""
    onAccountKeyChanged: password.text = ""
    onHoldChanged: if (hold !== "") password.text = ""

    // The page calls it when Google gave the calendar: hold until the first sync ends.
    function accountConnected(key) {
        if (!visible || hold !== "") return
        keptAccounts = accounts
        connected = accounts.find(a => a.key === key) ?? { key: key }
        keeping = key
        sawSync = false
        waitedEnough = false
        hold = "syncing"
        enough.restart()
        settle()
    }
    // Done when the calendars are in and the first sync ended (or took long enough). A sync that
    // failed, or no calendar after the wait while no sync runs, gives the page back: a sync that
    // never showed (it ended before the connection, or did not start) must not hold it forever.
    property bool sawSync: false
    property bool waitedEnough: false
    // The longest "Getting your events" waits for the first sync (as first-run mail setup).
    property int syncWaitMax: 15000
    readonly property var connectedSync: connected ? syncStates[connected.key] ?? {} : {}
    onConnectedSyncChanged: {
        if (connectedSync.syncing) sawSync = true
        settle()
    }
    onCalendarsAvailableChanged: settle()
    function settle() {
        if (hold !== "syncing") return
        const ended = sawSync && !connectedSync.syncing
        if (calendarsAvailable && (ended || waitedEnough)) {
            hold = "done"
            // Not inside the change of `connectedSync` that called this: `finish` clears it
            // (a binding loop).
            if (Theme.motionScale === 0) Qt.callLater(finish)
        } else if (!calendarsAvailable && !connectedSync.syncing
                   && (ended && ["failed", "offline"].includes(connectedSync.state) || waitedEnough)) {
            Qt.callLater(release)
        }
    }
    Timer {
        id: enough
        interval: setup.syncWaitMax
        onTriggered: { setup.waitedEnough = true; setup.settle() }
    }
    function release() {
        hold = ""
        connected = null
        keeping = ""
    }
    function finish() {
        release()
        handOff()
    }

    // 0-1700 ms: the scene's done sequence (the text rises at 600 ms). 1900 ms: the column fades
    // out (ease-exit) while the week fades in.
    SequentialAnimation {
        id: done
        running: setup.hold === "done" && Theme.motionScale > 0
        PauseAnimation { duration: 1900 * Theme.motionScale }
        ScriptAction { script: { setup.leave(); setup.keeping = ""; setup.handOff() } }
    }
    // The page shows again when no calendar is left (the column has faded out).
    onFaded: {
        hold = ""
        connected = null
        setup.column.opacity = 1
        setup.column.scale = 1
    }

    readonly property string startTitle: many ? qsTr("Add your calendars")
        : alone ? qsTr("Add your %1 calendar").arg(account?.name ?? "")
        : caldav ? qsTr("Add your %1 calendar").arg(provider)
        : qsTr("Add your Google calendar")
    readonly property string startBody: !alone
        ? qsTr("See and manage your events next to your mail, and let people book time with you.")
        : caldav ? qsTr("%1. Hyperbox signs in with your mail password.").arg(account.address)
        : qsTr("%1. Its events show next to your other calendars.").arg(account?.address ?? "")
    readonly property string calendarlessBody: {
        const names = calendarless.length > 1
            ? qsTr("%1 and %2").arg(calendarless.slice(0, -1).join(", ")).arg(calendarless[calendarless.length - 1])
            : calendarless[0] ?? ""
        const add = qsTr("Add an account that has one, such as Google, iCloud or Fastmail.")
        if (!names) return add
        return (calendarless.length > 1 ? qsTr("%1 do not share their calendars with mail apps.")
                                        : qsTr("%1 does not share its calendar with mail apps.")).arg(names)
            + " " + add
    }
    // The provider's line only when the provider is the reason (a Microsoft account from before
    // its calendar came with the sign-in has none to name).
    readonly property var scopedCopy: scopedAccount ? [qsTr("%1 has no calendar").arg(scopedAccount.name),
        scopedAccount.calendarless ? qsTr("%1 does not share its calendar with mail apps.").arg(scopedAccount.provider || scopedAccount.name) : ""] : []
    readonly property var copy: ({
        start: [startTitle, startBody],
        waiting: [qsTr("Continue in your browser"), qsTr("Allow Hyperbox to see your calendar, then come back.")],
        connecting: [qsTr("Getting your events"), qsTr("This takes a few seconds.")],
        syncing: [qsTr("Getting your events"), qsTr("This takes a few seconds.")],
        done: [qsTr("Your calendar is ready"),
               connected?.google === false ? qsTr("Your %1 events are here.").arg(connected.service || connected.name)
                                           : qsTr("Your Google events are here.")],
        password: [qsTr("%1 needs an app password").arg(provider),
                   qsTr("Your mail password does not open the calendar. Make an app password with calendar access in your %1 settings.").arg(provider)],
        none: [qsTr("No calendar found"), qsTr("Hyperbox did not find a calendar for %1.").arg(account?.address ?? "")],
        failed: [startTitle, account ? noticeFor(account.key).message ?? "" : ""],
        wrongAccount: [qsTr("That is a different Google account"),
                       many ? qsTr("You chose %1 for %2. On the Google page, choose %3.").arg(chosenAddress)
                                  .arg(wrongAccount?.name || wrongAccount?.address || "").arg(wrongAccount?.address ?? "")
                            : qsTr("You chose %1. On the Google page, choose %2.").arg(chosenAddress).arg(wrongAccount?.address ?? "")],
        denied: [qsTr("Google did not allow access"),
                 many ? qsTr("Allow calendar access on the Google page, or connect another account.")
                      : qsTr("Allow calendar access on the Google page.")],
        offline: [startTitle, qsTr("Hyperbox is offline. Connect to the internet to continue.")]
    })

    readonly property var words: empty ? [scopedCopy[0] ?? qsTr("Your accounts have no calendar"), scopedCopy[1] ?? calendarlessBody]
                                       : copy[phase]

    // One row for each account, in the step on show. Google's Connect opens the browser; CalDAV's
    // does not.
    function row(account) {
        const phase = shown.phase
        const connect = account.google ? { label: qsTr("Connect"), variant: "secondary", icon: "external" }
                                       : { label: qsTr("Connect"), variant: "secondary" }
        const off = Object.assign({}, connect, { disabled: true })
        const base = { tone: account.tone ?? 1, name: account.name || account.address, detail: account.address, state: "off" }
        const notice = noticeFor(account.key)
        if (phase === "waiting")
            return Object.assign(base, account.key === authorizing
                ? { state: "run", detail: qsTr("finish in your browser"), action: { label: qsTr("Cancel") } }
                : { action: off })
        if (["connecting", "syncing", "done"].includes(phase))
            return Object.assign(base, account.key === connecting || account.key === connected?.key
                ? { state: "run", detail: qsTr("getting events…") } : { action: off })
        if (phase === "wrongAccount" && account.key === wrongAccount?.key)
            return Object.assign(base, { state: "paused", detail: qsTr("different Google account"),
                action: { label: qsTr("Try again"), variant: "secondary", icon: "external" } })
        if (phase === "denied" && account.key === deniedKey)
            return Object.assign(base, { state: "paused", detail: qsTr("access not allowed"),
                action: { label: qsTr("Try again"), variant: "secondary", icon: "external" } })
        if (notice.state === "password")
            return Object.assign(base, { state: "paused", detail: qsTr("needs a calendar password"),
                action: { label: qsTr("Add password"), variant: "secondary", disabled: !online } })
        if (notice.state === "noCalendar")
            return Object.assign(base, { detail: qsTr("no calendar found") })
        if (notice.state === "connectFailed")
            return Object.assign(base, { state: "paused", detail: qsTr("could not connect"),
                action: { label: qsTr("Try again"), variant: "secondary", disabled: !online } })
        return Object.assign(base, { action: online ? connect : off })
    }

    // The column is 400 px wide: the account list fills it.
    columnWidth: 400

    step: stepColumn

    Loader {
        Layout.alignment: Qt.AlignHCenter
        Layout.preferredWidth: 176
        Layout.preferredHeight: 200
        active: setup.visible
        sourceComponent: OnboardScene {
            ground: setup.ground
            mode: setup.phase === "waiting" || setup.phase === "password" ? "waiting"
                : setup.phase === "syncing" || setup.phase === "connecting" ? "syncing"
                : setup.phase === "done" ? "done"
                : setup.empty ? "rest" : "idle"
        }
    }
    ColumnLayout {
        id: stepColumn
        Layout.fillWidth: true
        spacing: 0

        OnboardWords {
            titleItem.objectName: "calendarSetupTitle"
            title: setup.shownWords[0]
            body: setup.shownWords[1]
            rising: setup.phase === "done"
        }
        ServiceList {
            id: list
            objectName: "calendarSetupAccounts"
            visible: setup.shown.many && setup.shown.phase !== "done"
            Layout.alignment: Qt.AlignHCenter
            Layout.topMargin: 24
            Layout.preferredWidth: 400
            Layout.maximumWidth: 400
            label: qsTr("Accounts")
            services: setup.rowAccounts.map(account => setup.row(account))
            onActionClicked: index => {
                const account = setup.rowAccounts[index]
                if (setup.phase === "waiting") setup.cancelRequested()
                else if (setup.noticeFor(account.key).state === "password") setup.scopeRequested(account.key)
                else setup.connectRequested(account, "")
            }
        }
        Button {
            objectName: setup.caldav ? "connectCalendar" : "connectGoogleCalendar"
            visible: !setup.shown.many && !setup.shown.empty && ["start", "denied", "wrongAccount", "failed", "offline"].includes(setup.shown.phase)
            Layout.alignment: Qt.AlignHCenter
            Layout.topMargin: 24
            variant: "primary"
            size: "lg"
            icon.name: setup.caldav ? "calendar" : "google"
            text: ["denied", "wrongAccount", "failed"].includes(setup.shown.phase) ? qsTr("Try again")
                : setup.caldav ? qsTr("Connect calendar") : qsTr("Connect Google Calendar")
            enabled: setup.online
            onClicked: setup.connectRequested(setup.account, "")
        }
        // The calendar's own app password (.ob__pw: 320 px): the field, the provider's settings
        // page as a small link under it, then Connect and Back at full width.
        ColumnLayout {
            id: passwordForm
            visible: setup.shown.phase === "password"
            Layout.alignment: Qt.AlignHCenter
            Layout.topMargin: 24
            Layout.preferredWidth: 320
            Layout.maximumWidth: 320
            spacing: 12
            function connect() {
                if (password.text.trim() === "") password.input.forceActiveFocus()
                else if (setup.online) setup.connectRequested(setup.account, password.text)
            }
            TextField {
                id: password
                objectName: "calendarAppPassword"
                Layout.fillWidth: true
                label: qsTr("App password")
                icon: "lock"
                echoMode: TextInput.Password
                error: setup.phase === "password" && setup.account ? setup.noticeFor(setup.account.key).message ?? "" : ""
            }
            Connections {
                target: password.input
                function onAccepted() { passwordForm.connect() }
            }
            Button {
                objectName: "calendarPasswordSettings"
                visible: !!setup.account?.passwordHelp
                Layout.topMargin: -6
                variant: "ghost"
                size: "sm"
                icon.name: "external"
                text: qsTr("Open %1 settings").arg(setup.provider)
                onClicked: setup.openUrl(setup.account.passwordHelp)
            }
            ColumnLayout {
                Layout.fillWidth: true
                Layout.topMargin: 4
                spacing: 6
                Button {
                    objectName: "connectAppPassword"
                    Layout.fillWidth: true
                    variant: "primary"
                    size: "lg"
                    text: qsTr("Connect")
                    enabled: setup.online
                    onClicked: passwordForm.connect()
                }
                Button {
                    objectName: "calendarPasswordBack"
                    Layout.fillWidth: true
                    variant: "ghost"
                    size: "lg"
                    text: qsTr("Back")
                    enabled: !!setup.account
                    onClicked: setup.backRequested(setup.account.key)
                }
            }
        }
        Button {
            objectName: "addAnotherAccount"
            visible: setup.shown.empty && !setup.shown.scoped
            Layout.alignment: Qt.AlignHCenter
            Layout.topMargin: 24
            variant: "primary"
            size: "lg"
            icon.name: "plus"
            text: qsTr("Add another account")
            onClicked: setup.addAccountRequested()
        }
        Button {
            objectName: "addCaldavSetupButton"
            visible: !setup.shown.scoped && !["waiting", "connecting", "syncing", "done"].includes(setup.shown.phase)
            Layout.alignment: Qt.AlignHCenter
            Layout.topMargin: setup.shown.phase === "none" ? 24 : 8
            variant: setup.shown.phase === "none" ? "primary" : "ghost"
            size: "lg"
            icon.name: "calendar"
            text: qsTr("Add CalDAV calendar")
            onClicked: setup.addCaldavRequested()
        }
        Button {
            objectName: "showAllCalendars"
            visible: setup.shown.empty && setup.shown.scoped
            Layout.alignment: Qt.AlignHCenter
            Layout.topMargin: 24
            size: "lg"
            icon.name: "layers"
            text: qsTr("Show all calendars")
            onClicked: setup.showAllRequested()
        }
        // The browser sign-in waits: Cancel, and Google's page again for a browser that was
        // closed (.ob__cta: 8 px apart).
        Button {
            objectName: "cancelGoogleCalendar"
            visible: !setup.shown.many && setup.shown.phase === "waiting"
            Layout.alignment: Qt.AlignHCenter
            Layout.topMargin: 24
            size: "lg"
            text: qsTr("Cancel")
            onClicked: setup.cancelRequested()
        }
        Button {
            objectName: "calendarOpenBrowserAgain"
            visible: !setup.shown.many && setup.shown.phase === "waiting"
            Layout.alignment: Qt.AlignHCenter
            Layout.topMargin: 8
            variant: "ghost"
            size: "sm"
            icon.name: "external"
            enabled: setup.browserUrl !== ""
            text: qsTr("Open the browser again")
            onClicked: setup.openUrl(setup.browserUrl)
        }
    }
}
