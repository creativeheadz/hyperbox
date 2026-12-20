import QtQuick
import QtQuick.Dialogs
import QtQuick.Layouts
import QtQuick.Templates as T
import Hyperbox
import Hyperbox.Ui

// Adding an account: first-run setup and "add account" (journey spec
// the guided setup for every provider).
// Artboard MailOnboard (Hyperbox Screens): one page for the whole flow. The onboarding scene and
// its words stay; under them one 320 px slot holds the step (welcome, address, checking, password,
// wrong, manual, proton, confirm, calendar, waiting, syncing, done). The states with no board of
// their own keep the parts of SetupAddress, ImapLimits, SetupCalendar, SetupMicrosoft and
// SetupProton in that slot: what Hyperbox found, the limits, the calendar on another host, the
// Bridge certificate, the browser sign-in that ended badly.
//
// The slot follows `step`, `busy` and `problem` (`view`). Google and Microsoft sign in in the
// browser with no lookup. "Other provider" finds the provider from the address (AccountSetup.find,
// ADR 0016 D8) and shows what it found in place: an app-password provider with its how-to and the
// password, a Google or Microsoft domain to sign in with, Proton Mail Bridge, servers to confirm,
// or no settings. Proton reads Bridge's certificate with no sign-in (AccountSetup.findBridge); the
// person trusts it, and the check and the saved account accept only that certificate.
// AccountSetup tests the servers, finds the CalDAV calendar (no pick step: every calendar found
// is connected) and saves the account; the Google and Microsoft paths call MailService.
// A step change cross-fades the words and the slot in place; the scene follows the step and
// never leaves. After the first account is saved, first-run setup holds the page: "Getting your
// mail" until its newest mail is in, then the done sequence and the hand-off to the inbox (`added`).
// Gmail (artboards GmailConnect and GmailConnectThemes): every Google entry (the chooser, a
// typed gmail.com address, a Google Workspace domain) opens the Gmail page with three paths: the
// Google sign-in, an app password, and the person's own Google app. Until Google ends its review
// of Hyperbox, Google can refuse the sign-in; the next step is always on the page, and
// `refusedBy` hides a link or a Back to a path that already failed.
// Accounts from other mail apps (artboard MoveIn, docs/adr/0027): Migrate looks for the accounts
// of Thunderbird, Geary and the others on this computer each time the chooser shows. When it finds
// one that Hyperbox can add, a card above the provider buttons offers them (importChoose: the
// person picks), then each one comes in through the steps above (importSignIn: the servers come
// from the other app, the person signs in again; an IMAP account whose servers need a check opens
// the server form first; Google and Microsoft sign in in the browser), and a summary ends the
// queue (importSummary). Skip moves on to the next account; an account that is already in
// Hyperbox is skipped with its reason. Hyperbox never reads the other app's passwords.
// The capture driver and the tests set the state properties directly.
Rectangle {
    id: root

    // First run needs an account. A person adding another can close the provider chooser.
    property bool firstRun: true
    // This flow started as first-run setup: it keeps its pages after the account is saved, when
    // `firstRun` turns false.
    property bool onboarding: false
    onFirstRunChanged: if (firstRun) onboarding = true
    // welcome (the chooser) | address (Other provider) | manual | limits | calendar | google |
    // microsoft | microsoftConfirm | gmail (the Gmail page) | gmailPassword | gmailHelp (Google
    // shows no App passwords page) | ownApp (your own Google app) | gmailCalendar (after an app
    // password connects) | ownAppTesting (Google ends the own app's sign-in in 7 days) |
    // importChoose | importSignIn | importSummary (accounts from other mail apps)
    property string step: "welcome"
    // "" | finding | imap | smtp | calendar | saving | keyring | cancelling (Google)
    property string busy: ""
    // What went wrong, or null. From the test: { kind: offline | password | not_found |
    // certificate | connect | keyring, side: imap | smtp, reason }; else { kind: duplicate |
    // microsoft | failed | invalid | google, text }.
    property var problem: null
    // The browser sign-in the person picked: google | microsoft, or "".
    property string profile: ""
    // AccountSetup's `found` answer (settings and profile), or null.
    property var found: null
    // The person said yes to servers that are not confirmed (ADR 0016 D8).
    property bool confirmed: false
    // A passed test: { settings, can_move, has_archive }.
    property var checked: null
    // The account is saved: "Connected" shows for min-spinner, then `added` (T7).
    property bool connected: false
    // The calendar step: AccountSetup's `calendarFound` answer that needs the person ({ kind,
    // host, url }), or null.
    property var calendarProblem: null
    // The calendar address the person types, its user name (when it differs from mail), and its
    // own app password.
    property string calendarUrl: ""
    property string calendarUser: ""
    property string calendarPassword: ""
    // The running request: { url, own } (own: it sends the calendar's own password).
    property var calendarRequest: null
    // The calendar found ({ home_set, host, discovered, calendars, own }), or null.
    property var calendar: null
    // The step that ran the mail check: Back from limits goes there.
    property string checkStep: "address"
    // The step that ran the calendar check: a refused save goes back there.
    property string mailStep: "address"
    // The browser sign-in page (Google or Microsoft), to open it again.
    property string googleUrl: ""
    // Opens a page in the browser; a test puts its own function here.
    property var openUrl: url => Qt.openUrlExternally(url)
    // A Microsoft sign-in that waits for "Add account": { address, mail, sending }, or null.
    property var microsoftSignedIn: null
    // Which browser sign-in the keyring check is for: google | microsoft.
    property string browserIssuer: "google"
    // How a browser sign-in (Google or Microsoft) ended badly (journey spec G4):
    // { state, text, details }, or null. The Connecting card shows it with its next step.
    property var googleError: null
    // No answer while the browser is open: Google may show "Access blocked". The banner shows
    // after `blockedAfter` ms, or when the window is active again after the browser was open
    // for `returnAfter` ms, whichever comes first; a due banner waits for the active window.
    // The wait goes on.
    property bool googleBlocked: false
    property int blockedAfter: 60000
    property int returnAfter: 15000
    property bool blockDue: false
    // When the browser opened (Date.now()), or 0.
    property double browserSince: 0
    property bool showDetails: false
    readonly property bool hasDetails: googleError !== null && googleError.details !== ""
    // The step that opened a browser sign-in: Cancel after an error goes back there.
    property string googleFrom: "welcome"
    // Proton Mail Bridge (SetupProton): looking | notRunning | password | trust, and the
    // certificate Bridge showed (AccountSetup's `bridgeFound` answer).
    property string bridge: "looking"
    property var bridgeCertificate: null
    // The re-check of a Bridge that is not running.
    property int bridgeRetryAfter: 5000
    // A browser sign-in waits or ended badly (Connecting, SetupMicrosoft waiting).
    readonly property bool inBrowser: step === "google" || step === "microsoft"
    readonly property string googleState: step === "google" && googleError ? googleError.state : ""
    // Google refused the sign-in (the limit for apps in review, a Workspace admin), the person
    // said no, or the consent did not allow mail: each has its own page.
    readonly property bool googleRefusal: ["refused", "refusedAdmin", "denied", "partial"].includes(googleState)
    readonly property var googleBanner: {
        if (!googleError) return null
        const st = googleError.state
        return {
            tone: st === "offline" || st === "partial" ? "warning" : st === "duplicate" ? "" : "danger",
            icon: st === "offline" ? "wifi-off" : st === "keyring" ? "lock" : st === "duplicate" ? "check" : "alert",
            text: st === "refused" ? limitText : googleError.text
        }
    }
    readonly property string limitText: qsTr("Until Google ends its review of Hyperbox, Google limits how many people can sign in to Hyperbox, and that limit is full. An app\u00a0password still connects mail and sending.")

    // ---- Gmail (artboard GmailConnect) ----

    // Hyperbox's own Google sign-in. Google lets an unverified app sign in only a fixed number of
    // people for the life of the project, and that number is almost used up. Until Google's
    // security assessment (CASA) of Hyperbox ends, every Gmail entry opens the app password page,
    // as after a refusal for the limit; the person's own Google app stays a quiet link.
    property bool googleSignIn: false
    // Where the Gmail page came from: welcome (the chooser) | address (a typed Google address).
    property string gmailFrom: "welcome"
    // How Google refused this setup's last browser sign-in: none | limit | admin. Set by a refusal,
    // and back to none (limit while the Google sign-in is off) when a new browser sign-in starts.
    readonly property string noRefusal: googleSignIn ? "none" : "limit"
    property string refusedBy: noRefusal
    // The refusal page to go back to from the app password and the own app paths.
    property var lastRefusal: null
    // The app password page: the person tried to go on, so a short password says why.
    property bool passwordTried: false
    // Your own Google app: the file chosen (a path or file URL), what it is ({ ok, file, project,
    // kind }, or null), and the four steps opened again after a good file.
    property string clientFileUrl: ""
    property var clientFile: null
    property bool ownSteps: false
    // The own app adds only the calendar to the account saved with an app password.
    property bool ownForCalendar: false
    // The project of the person's own Google app, when one is kept; a test sets its own.
    property string ownProject: AccountSetup.googleProject
    // The account an app password saved ({ id, name }), for its calendar.
    property var savedAccount: null
    // Its calendar sign-in: "" | waiting | connected | failed, with the copy of a failure.
    property string calendarSignIn: ""
    property string calendarSignInText: ""
    // Google ends the sign-in of the own app's account (ms since the epoch): ownAppTesting.
    property double testingEnds: 0
    property int testingAccount: -1
    // An answer that waits for the window to be active (Google answered while the browser had
    // the focus); the picture keeps waiting until then.
    property var pendingAnswer: null
    property bool windowActive: Window.active
    // Brings the window to the front; Main gives its own (`bringToFront`), a test its own.
    property var raiseWindow: () => {
        const w = Window.window
        if (w) {
            w.raise()
            w.requestActivate()
        }
    }
    // Opens the file dialog for the client file; a test puts its own function here.
    property var chooseClientFile: () => clientDialog.open()
    // A focus that follows a key (Enter, Esc) shows its ring; one after a click does not.
    property bool keyArrival: false

    readonly property bool googleAddress: found !== null && (found.known === "gmail" || found.profile === "google")
    readonly property bool workspace: domain !== "" && !["gmail.com", "googlemail.com"].includes(domain)
    // A 16-letter app password; Google shows it in four groups, so spaces do not count.
    readonly property string appPasswordText: password.replace(/\s+/g, "")
    readonly property bool appPasswordValid: /^[A-Za-z]{16}$/.test(appPasswordText)
    readonly property string gmailPasswordError: step !== "gmailPassword" ? ""
        : problemKind === "password" && !sendingProblem ? qsTr("Google did not accept this app password.")
        : passwordTried && password !== "" && !appPasswordValid ? qsTr("App passwords have 16\u00a0letters. This one does not.")
        : ""

    readonly property var warnSteps: [
        [qsTr("On the warning page, select "), { strong: qsTr("Advanced") }, qsTr(", then "), { strong: qsTr("Go to Hyperbox (unsafe)") }, "."],
        [qsTr("Check "), { strong: qsTr("Select all") }, qsTr(", then select "), { strong: qsTr("Continue") }, "."]
    ]
    readonly property var ownAppSteps: [
        [qsTr("Make a project, then turn on the "), { strong: qsTr("Gmail API") }, qsTr(" and the "), { strong: qsTr("Google Calendar API") }, "."],
        [qsTr("In "), { strong: qsTr("Google Auth Platform") }, qsTr(", select "), { strong: qsTr("Get\u00a0started") }, qsTr(": app name "), { strong: "Hyperbox" }, qsTr(", your email address, Audience "), { strong: qsTr("External") }, "."],
        [qsTr("In "), { strong: qsTr("Clients") }, qsTr(", make a "), { strong: qsTr("Desktop\u00a0app") }, qsTr(" client and download its JSON file.")],
        [qsTr("In "), { strong: qsTr("Audience") }, qsTr(", select "), { strong: qsTr("Publish\u00a0app") }, qsTr(". In Testing, Google ends the sign-in every 7\u00a0days.")]
    ]
    // Google's pages for each path.
    readonly property var googlePages: ({
        appPasswords: "https://myaccount.google.com/apppasswords",
        twoStep: "https://myaccount.google.com/signinoptions/two-step-verification",
        cloud: "https://console.cloud.google.com/auth/overview",
        audience: "https://console.cloud.google.com/auth/audience"
    })

    // The form. The ports follow the security until the person types one.
    property string address: ""
    property string password: ""
    property string user: ""
    property string imapHost: ""
    property int imapPort: 993
    property string imapSecurity: "tls"
    property string smtpHost: ""
    property int smtpPort: 465
    property string smtpSecurity: "tls"
    property bool sentCopy: true

    // ---- Accounts from other mail apps (artboard MoveIn, docs/adr/0027) ----

    // Migrate's answer: [{ app, name, install, place, profile_name, accounts }], or null until it comes. Each
    // account that Hyperbox can add carries `found`, the answer `fill()` takes.
    property var mailApps: null
    // The choose step's rows that are on, by key "<group>/<row>" (ImportList).
    property var importChecked: ({})
    // The accounts the person chose ([{ account, app }]), the place in them (-1: none runs), and
    // what came of each one: [{ address, kind, name, calendars, done, reason }].
    property var importQueue: []
    property int importIndex: -1
    property var importResults: []
    readonly property bool importing: importIndex >= 0 && importIndex < importQueue.length
    readonly property var importAccount: importing ? importQueue[importIndex].account : null
    readonly property string importApp: importing ? importQueue[importIndex].app : ""
    readonly property string importKind: importAccount ? importAccount.kind : ""
    readonly property string importCheck: importAccount ? importAccount.check : ""
    // The pages of one account in the queue: each has Skip this account.
    readonly property var importSkipViews: ["importSignIn", "manual", "proton", "trust", "gmail", "gmailPassword", "gmailHelp", "ownApp", "browserError"]
    // Every account found, as rows of the choose step.
    readonly property var importRows: {
        const rows = []
        const apps = mailApps ?? []
        for (let g = 0; g < apps.length; g++)
            for (let i = 0; i < apps[g].accounts.length; i++)
                rows.push({ key: g + "/" + i, app: apps[g], account: apps[g].accounts[i] })
        return rows
    }
    // The other apps by name (two Thunderbird profiles are one app).
    readonly property var importAppNames: (mailApps ?? []).map(a => a.name).filter((name, i, all) => all.indexOf(name) === i)
    // The addresses Hyperbox can add: the same address in two apps is one account.
    readonly property var importAddresses: importRows.filter(r => canImport(r.account))
        .map(r => r.account.address.toLowerCase()).filter((a, i, all) => all.indexOf(a) === i)
    readonly property bool importOffered: importAddresses.length > 0
    // The found card unfolds on the chooser when the answer comes (0 to 1); elsewhere it is
    // there at once.
    property real importReveal: importOffered ? 1 : 0
    Behavior on importReveal {
        enabled: root.shownView === "welcome" && root.settled
        NumberAnimation {
            duration: Theme.duration.slow * Theme.motionScale
            easing.type: Easing.BezierSpline; easing.bezierCurve: Theme.easing.standard
        }
    }
    readonly property int importCount: importRows.filter(r => importChecked[r.key] === true && canImport(r.account)).length
    // The summary: each account that came in, and each one skipped with why.
    readonly property var importSteps: importResults.map(r => r.done
        ? { state: "done", label: r.address, meta: r.kind === "google" ? qsTr("Gmail") : r.kind === "microsoft" ? qsTr("Outlook") : qsTr("IMAP") }
        : { state: "info", label: r.address, meta: qsTr("skipped"), detail: r.reason !== "" ? r.reason : qsTr("Add it later in Settings › Accounts.") })
    readonly property int importDone: importResults.filter(r => r.done).length
    // An IMAP account's servers as the sign-in step shows them.
    readonly property var importFacts: [
        { label: qsTr("Incoming"), value: imapHost + " · " + securityName(imapSecurity) },
        { label: qsTr("Outgoing"), value: smtpHost + " · " + securityName(smtpSecurity) }
    ]
    function securityName(security) { return security === "tls" ? "TLS" : "STARTTLS" }
    function canImport(account) { return !account.added && account.kind !== "pop" && !!account.found }
    function sameAddress(a, b) { return a.trim().toLowerCase() === b.trim().toLowerCase() }
    readonly property string signedInAlreadyIn: qsTr("The account you signed in to is already in Hyperbox.")

    // "Add them": the choose step, with each address on once (its first app's row).
    function chooseImports() {
        const on = {}
        const seen = []
        for (const r of importRows) {
            const address = r.account.address.toLowerCase()
            if (!canImport(r.account) || seen.includes(address)) continue
            seen.push(address)
            on[r.key] = true
        }
        importChecked = on
        problem = null
        step = "importChoose"
    }
    // A row click: one row per address is on, so an address never comes in twice.
    function toggleImport(key) {
        const row = importRows.find(r => r.key === key)
        if (!row || !canImport(row.account)) return
        const on = Object.assign({}, importChecked)
        if (on[key]) delete on[key]
        else {
            for (const r of importRows)
                if (r.key !== key && sameAddress(r.account.address, row.account.address)) delete on[r.key]
            on[key] = true
        }
        importChecked = on
    }
    // "Add N accounts": the queue, in the order of the list.
    function startImport() {
        importQueue = importRows.filter(r => importChecked[r.key] === true && canImport(r.account))
            .map(r => ({ account: r.account, app: r.app.name }))
        importResults = []
        importIndex = -1
        importNext(null)
    }
    // Ends the account on show with its result, then starts the next one, or the summary.
    function importNext(result) {
        if (result !== null && importing) {
            const account = importAccount
            const row = Object.assign({ address: account.address, kind: importKind,
                name: "", calendars: [], done: false, reason: "" }, result)
            const saved = result.saved ?? ""
            if (result.done && saved !== "" && !sameAddress(saved, account.address)) {
                // A browser sign-in picked another account: that one came in and keeps its
                // own names; the asked account is not in Hyperbox.
                importResults = importResults.concat([Object.assign({}, row, { address: saved }),
                    Object.assign({}, row, { done: false, calendars: [], reason: qsTr("You signed in to %1 instead.").arg(saved) })])
            } else {
                // The account came in: it takes the other app's label and sender name, and the
                // inbox and its toast name it so.
                if (result.done) {
                    const kept = Migrate.keepNames(account.address, account.label ?? "", account.name ?? "")
                    if (kept !== "") row.name = kept
                }
                importResults = importResults.concat([row])
            }
        }
        connectedHold.stop()
        connected = false
        busy = ""
        problem = null
        checked = null
        calendar = null
        calendarProblem = null
        googleError = null
        microsoftSignedIn = null
        password = ""
        passwordTried = false
        googleBlocked = false
        refusedBy = noRefusal
        lastRefusal = null
        bridgeCertificate = null
        importIndex += 1
        if (!importing) return endImport()
        const account = importAccount
        // An address that came in earlier in this queue (a browser sign-in can pick another
        // account than the one asked for) is not added again; the summary shows it once.
        if (importResults.some(r => r.done && sameAddress(r.address, account.address)))
            return importNext(null)
        address = account.address
        // Every kind takes its servers: a Gmail account that goes on with an app password
        // checks Gmail's servers, never the previous account's.
        fill(account.found)
        profile = account.kind === "google" ? "google" : account.kind === "microsoft" ? "microsoft" : ""
        // Proton Mail through Bridge: Bridge's own steps (its certificate), as for a typed address.
        if (account.found.profile === "proton") {
            Qt.callLater(focusStep)
            return setUpBridge()
        }
        // Servers that need a check open the server form first, with its reason.
        step = account.needs_check ? "manual"
            : account.kind === "google" && !googleSignIn ? "gmailPassword" : "importSignIn"
        Qt.callLater(focusStep)
    }
    // "Skip this account": no account is saved; the summary says why.
    function skipImport(reason) {
        // After an app password save, the own app page adds only the calendar: the account is in.
        if (!importing || busy === "saving" || connected || ownForCalendar) return
        if (working || step === "proton") AccountSetup.cancel()
        lookingHold.stop()
        importNext({ done: false, reason: reason ?? "" })
    }
    // The queue ended: the summary, or the chooser again when nothing came in.
    function endImport() {
        importIndex = -1
        importQueue = []
        if (importDone > 0) {
            step = "importSummary"
            return
        }
        importResults = []
        address = ""
        found = null
        profile = ""
        step = "welcome"
    }
    // "Open the inbox": the app, with the first account that came in.
    function openInbox() {
        const done = importResults.filter(r => r.done)
        if (done.length === 0 || handedOff) return
        handedOff = true
        added(done[0].name, done.reduce((all, r) => all.concat(r.calendars ?? []), []))
    }

    // Back at the first step of a flow opened from the app, or "Open it" for an added address.
    signal closed()
    // The account is saved and syncs; `calendars` ([{ name, color }]) are the ones it connected.
    signal added(string name, var calendars)

    // For the tests: the controls they click and read.
    readonly property Item googleButton: chooser.google
    readonly property Item microsoftButton: chooser.microsoft
    readonly property Item otherButton: chooser.other
    readonly property alias cancelButton: sceneCancel
    readonly property alias scenePage: scenePage
    readonly property Item sceneItem: sceneLoader.item
    readonly property Item sceneAppPasswordButton: blockedBanner.actionItem
    readonly property Item sceneTitle: sceneWords.titleItem
    readonly property Item sceneBody: sceneWords.bodyItem
    readonly property alias lookingSteps: lookingSteps
    readonly property alias foundCard: foundCard
    readonly property alias editButton: editButton
    readonly property alias settingsLink: settingsLink
    readonly property alias openAgainLink: openAgainLink
    readonly property alias gmailCard: gmailCard
    readonly property alias waysList: waysList
    readonly property alias quietLinks: quietLinks
    readonly property alias blockedBanner: blockedBanner
    readonly property alias waitSteps: waitSteps
    readonly property alias clientIdField: clientIdField
    readonly property alias appPasswordCard: appPasswordCard
    readonly property alias signInOffBanner: signInOffBanner
    readonly property alias noPasswordPageButton: noPasswordPageButton
    readonly property alias gmailHelpCard: gmailHelpCard
    readonly property alias ownAppCard: ownAppCard
    readonly property alias stepsToggle: stepsToggle
    readonly property alias clientFileField: clientFileField
    readonly property alias changeFileButton: changeFileButton
    readonly property alias clientFileOk: clientFileOk
    readonly property alias calendarSteps: calendarSteps
    readonly property alias secondaryButton: secondaryButton
    readonly property alias testingCard: testingCard
    readonly property alias addressField: addressField
    readonly property alias passwordField: passwordField
    readonly property alias imapHostField: imapHostField
    readonly property alias imapPortField: imapPortField
    readonly property alias imapSecurityField: imapSecurityField
    readonly property alias statusCard: statusCard
    readonly property alias problemBanner: problemBanner
    readonly property alias connectSteps: connectSteps
    readonly property alias backButton: backButton
    readonly property alias primaryButton: primaryButton
    readonly property alias googleBannerItem: googleBannerItem
    // The quiet "Use an app password" link of a browser sign-in that ended badly.
    readonly property Item appPasswordButton: quietLinks.link("password")
    readonly property alias anotherAccountButton: anotherAccountButton
    readonly property alias detailsButton: detailsButton
    readonly property alias calendarUrlField: calendarUrlField
    readonly property alias calendarHelp: calendarHelp
    readonly property alias calendarFacts: calendarFacts
    readonly property alias calendarPasswordField: calendarPasswordField
    readonly property alias bridgeHelp: bridgeHelp
    readonly property alias bridgeSteps: bridgeSteps
    readonly property alias bridgePasswordField: bridgePasswordField
    readonly property alias bridgeCard: bridgeCard
    readonly property alias importCard: importCard
    readonly property alias importList: importList
    readonly property alias importFactsItem: importFactsItem
    readonly property alias importEditLink: importEditLink
    readonly property alias importSkipButton: importSkipButton
    readonly property alias importSummarySteps: importSummarySteps
    readonly property alias importCheckBanner: importCheckBanner

    readonly property string preset: found && found.known ? found.known : ""
    readonly property string domain: address.indexOf("@") >= 0 ? address.slice(address.lastIndexOf("@") + 1).trim().toLowerCase() : ""
    readonly property string providerName: found && found.name ? found.name : domain
    readonly property bool hasSettings: found !== null && found.settings !== null && found.settings !== undefined
    // Servers from DNS: the person confirms them before the password goes there (ADR 0016 D8).
    readonly property bool unverified: found !== null && found.source !== "none" && found.verified === false
    readonly property bool working: busy !== ""
    readonly property string problemKind: problem ? problem.kind : ""
    readonly property bool sendingProblem: problem !== null && problem.side === "smtp"
    // The mail check, its calendar check (before the calendar step) and the save (T7).
    readonly property bool connecting: ["imap", "smtp", "saving"].includes(busy) || (busy === "calendar" && step !== "calendar")
    // A CalDAV calendar: the profile names its host, or an unknown provider may have one.
    // Google's calendar uses Google's sign-in.
    readonly property bool wantsCalendar: found !== null && (!!found.calendar_host || found.profile === "generic")
    readonly property string calendarKind: calendarProblem ? calendarProblem.kind : ""
    // SetupCalendar notFound, checking, notCalendar: the calendar address to type.
    readonly property bool calendarAddressCard: ["not_found", "not_calendar", "invalid", "offline"].includes(calendarKind)
    readonly property string calendarHost: calendarProblem && calendarProblem.host ? calendarProblem.host : ""
    // Before discovery answers: the profile's CalDAV host, else the domain.
    readonly property string calendarStart: found && found.calendar_host ? found.calendar_host : domain

    // What the address step found (SetupAddress): "" while typing or looking | provider (an
    // app password with its how-to) | google | microsoft | proton (Proton Mail Bridge) |
    // gmailPassword | unverified | settings (published, no profile) | notFound.
    readonly property string result: {
        if (step !== "address" || !found || busy === "finding") return ""
        if (googleAddress) return "google"
        if (found.profile === "microsoft") return "microsoft"
        if (found.profile === "proton") return "proton"
        if (found.source === "none") return "notFound"
        if (appPasswordHint !== "") return "provider"
        return unverified ? "unverified" : "settings"
    }
    // The address step asks for the password.
    readonly property bool wantsPassword: ["provider", "settings"].includes(result) || (result === "unverified" && confirmed)

    // Islands: the page is one island on the chrome.
    readonly property bool islands: Theme.islands && width >= Theme.widthMedium
    color: islands ? Theme.navGround : Theme.canvas
    Rectangle {
        visible: root.islands
        anchors { fill: parent; margins: 6 }
        radius: Theme.radiusMd
        color: Theme.island
    }

    // The words of each preset (journey spec "Provider presets").
    readonly property var help: ({
        "": qsTr("Some providers need an app password. Your provider’s help pages say if yours does.")
    })
    readonly property string passwordError: step === "gmailPassword" ? gmailPasswordError
        : problemKind !== "password" || sendingProblem ? ""
        : appPasswordErrors[preset] ?? qsTr("%1 did not accept this password. Check it, or make a new one.").arg(providerName)
    // A provider that needs an app password says so again when it refuses one: people type
    // their sign-in password, and "check it" then reads as "it is wrong".
    readonly property var appPasswordErrors: ({
        fastmail: qsTr("Fastmail did not accept this app password. Your Fastmail password does not work here: make an app password in your Fastmail settings."),
        icloud: qsTr("Apple did not accept this app-specific password. Your Apple Account password does not work here: make an app-specific password in your Apple Account."),
        yahoo: qsTr("Yahoo did not accept this app password. Your Yahoo password does not work here: make an app password in your Yahoo account security settings.")
    })

    // The providers that need an app password (MailOnboard password): the hint under the field.
    // "Open <Provider> settings" opens the profile's page.
    readonly property var appPasswordHints: ({
        fastmail: qsTr("Fastmail needs an app password for mail apps. Make one in your Fastmail settings."),
        icloud: qsTr("Apple needs an app-specific password for mail apps. Make one in your Apple Account."),
        yahoo: qsTr("Yahoo needs an app password for mail apps. Make one in your Yahoo account security settings.")
    })
    readonly property string appPasswordHint: appPasswordHints[preset] ?? ""
    function helpPage(name) {
        return found && found.help ? found.help[name] ?? "" : ""
    }

    // The host of the JMAP server, which reads and sends on one host: the one found until the
    // check answers, then the one the check passed. Empty when the person typed servers by
    // hand, none was found, or the server refused JMAP and the check passed IMAP instead.
    readonly property string jmapSession: checked ? checked.jmap ?? ""
        : found && found.jmap && step !== "manual" && checkStep !== "manual" ? found.jmap : ""
    readonly property string jmapHost: jmapSession.replace(/^https:\/\/([^/:?#]+).*$/, "$1")
    readonly property string mailHostShown: jmapHost !== "" ? jmapHost : imapHost
    readonly property string sendHostShown: jmapHost !== "" ? jmapHost : smtpHost

    function serverFact(s) {
        return s.host + " · " + s.port + " · " + (s.security === "tls" ? "TLS" : "STARTTLS")
    }
    // What Hyperbox found, and what to do next: the title over the scene, the rest in a help card.
    readonly property var foundInfo: {
        const known = found && found.from === "profile"
        const browser = qsTr("Sign in with %1 in your browser. Hyperbox gets mail, sending and calendar from one sign-in, and never sees your password.")
        const servers = () => jmapHost !== ""
            ? [{ label: qsTr("Mail"), value: jmapHost + " · JMAP" }, { label: qsTr("Sending"), value: jmapHost + " · JMAP" }]
            : [{ label: qsTr("Mail"), value: serverFact(settings().imap) },
               { label: qsTr("Sending"), value: serverFact(settings().smtp) }]
        switch (result) {
        case "provider":
            return {
                icon: "check", tone: "success", title: qsTr("%1 account found").arg(providerName),
                subtitle: known ? qsTr("From the known providers") : qsTr("%1 uses %2").arg(domain).arg(providerName),
                text: appPasswordHint, facts: []
            }
        case "microsoft":
            return {
                icon: "microsoft", tone: "", title: qsTr("Microsoft account found"),
                subtitle: known ? qsTr("From the known providers") : qsTr("%1 uses %2").arg(domain).arg(providerName),
                text: browser.arg("Microsoft"), facts: []
            }
        case "proton":
            // A custom domain found by its mail server records: DNS has no proof, so the
            // person says yes to Bridge on this computer before Hyperbox connects to it.
            return known ? {
                icon: "check", tone: "success", title: qsTr("Proton account found"), subtitle: qsTr("From the known providers"),
                text: qsTr("Proton Mail works in Hyperbox through Proton Mail Bridge, an app from Proton that runs on this computer. The next step shows how to set it up."),
                facts: []
            } : {
                icon: "alert", tone: "warning", title: qsTr("Proton account found"),
                subtitle: qsTr("From the mail server records of %1").arg(domain),
                text: qsTr("Proton Mail works in Hyperbox through Proton Mail Bridge on this computer. Continue only if you use Bridge here: Hyperbox sends your Bridge password to it."),
                facts: [{ label: qsTr("Mail"), value: qsTr("Proton Mail Bridge on this computer") }]
            }
        case "unverified":
            return {
                icon: "alert", tone: "warning", title: qsTr("Servers found, not confirmed"),
                subtitle: found.from === "probe" ? qsTr("Found by trying the usual server names of %1").arg(domain)
                    : qsTr("From the mail server records of %1").arg(domain),
                text: qsTr("%1 does not publish its settings. Use these servers only if they belong to your provider: Hyperbox sends your password to them.").arg(domain),
                facts: servers()
            }
        case "settings":
            return {
                icon: "check", tone: "success", title: qsTr("Settings found"),
                subtitle: qsTr("Published by %1").arg(domain), text: "", facts: servers()
            }
        case "notFound":
            return {
                icon: "info", tone: "", title: qsTr("No settings found"), subtitle: domain,
                text: qsTr("Hyperbox did not find the servers for this address. Type them yourself: the help pages of your provider show them. Also check the address for a spelling error."),
                facts: []
            }
        default:
            return null
        }
    }
    // SetupCalendar's words for each state.
    readonly property string calendarTitle: calendarKind === "other_host" ? qsTr("Your calendar is on another server")
        : calendarKind === "password" ? qsTr("This password is for mail only")
        : qsTr("No calendar found")
    readonly property string calendarBody: calendarKind === "other_host" ? qsTr("%1 says its calendars are on another server. Hyperbox sends your password there only if you say yes.").arg(domain)
        : calendarKind === "password" ? qsTr("%1 did not let this app password open your calendars. Mail keeps working with it.").arg(providerName)
        : qsTr("Hyperbox could not find a calendar for %1. If your provider has one, paste its calendar address. Your provider’s help pages list it, often as the CalDAV address.").arg(domain)
    // The host a running re-check asks.
    readonly property string checkingHost: {
        const url = calendarRequest && calendarRequest.url ? calendarRequest.url : ""
        const match = url.match(/^https?:\/\/([^\/:?#]+)/i)
        return match ? match[1] : calendarStart
    }
    // SetupProton: the Bridge certificate as the trust card shows it.
    readonly property var bridgeFacts: [
        { label: qsTr("Address"), value: imapHost },
        { label: qsTr("Valid from"), value: bridgeCertificate ? Format.certificateDate(bridgeCertificate.valid_from) : "" }
    ].filter(f => f.value !== "")
    readonly property var bridgeDetails: bridgeCertificate
        ? [{ label: "SHA-256", value: Format.fingerprint(bridgeCertificate.fingerprint), mono: true }] : []
    readonly property string bridgePasswordError: problemKind === "password" && step === "proton"
        ? qsTr("Bridge did not accept this password. In Bridge, open Mailbox details and copy it again.") : ""
    readonly property string keyringText: qsTr("Hyperbox keeps your password in the system keyring, but no keyring is running. Start one, for example GNOME Keyring or KeePassXC.")
    readonly property var certificateReasons: ({
        unknown_issuer: qsTr("is not from a trusted authority (it may be self‑signed)"),
        expired: qsTr("has expired"),
        wrong_name: qsTr("is for a different server"),
        other: qsTr("is not valid")
    })

    // The host and port a problem is about.
    function problemHost() { return sendingProblem ? smtpHost : imapHost }
    function problemPort() { return sendingProblem ? smtpPort : imapPort }

    // The banner of a problem that has no field of its own (F8–F13).
    readonly property var banner: {
        switch (problemKind) {
        case "connect":
            return sendingProblem
                ? { tone: "danger", icon: "alert", action: qsTr("Edit sending settings"),
                    text: qsTr("Reading mail works, but sending does not: Hyperbox cannot connect to %1 on port %2.").arg(smtpHost).arg(smtpPort) }
                : { tone: "danger", icon: "alert", action: qsTr("Edit"),
                    text: qsTr("Hyperbox cannot connect to %1 on port %2. Check the port and security.").arg(imapHost).arg(imapPort) }
        case "password":
            return sendingProblem
                ? { tone: "danger", icon: "alert", action: qsTr("Edit sending settings"),
                    text: qsTr("Reading mail works, but sending does not: %1 did not accept the password.").arg(smtpHost) }
                : null
        case "certificate":
            return { tone: "danger", icon: "shield-off", action: qsTr("Edit"),
                     text: qsTr("The certificate of %1 %2. Hyperbox connects only to servers it can verify. Check the server name.")
                         .arg(problemHost()).arg(certificateReasons[problem.reason] ?? certificateReasons.other) }
        case "offline":
            return { tone: "warning", icon: "wifi-off", action: "", text: qsTr("You are offline. Connect to the internet.") }
        case "keyring":
            return { tone: "danger", icon: "lock", action: "", text: keyringText }
        case "duplicate":
            return { tone: "", icon: "check", action: "", text: qsTr("%1 is already in Hyperbox.").arg(address.trim()) }
        case "failed":
            return { tone: "danger", icon: "alert", action: "", text: qsTr("Hyperbox could not save the account. Try again.") }
        default:
            return null
        }
    }

    readonly property string primaryText: {
        if (connected) return qsTr("Connected")
        if (step === "importChoose") return importCount === 1 ? qsTr("Add 1 account") : qsTr("Add %1 accounts").arg(importCount)
        if (step === "importSummary") return qsTr("Open the inbox")
        if (step === "importSignIn") {
            if (importKind === "google") return qsTr("Continue with Google")
            if (importKind === "microsoft") return qsTr("Continue with Microsoft")
            return ["password", "connect", "offline", "keyring", "failed"].includes(problemKind) ? qsTr("Try again") : qsTr("Continue")
        }
        if (step === "calendar") return calendarKind === "other_host" ? qsTr("Use %1").arg(calendarHost)
            : calendarKind === "offline" ? qsTr("Try again") : qsTr("Connect")
        if (step === "gmail") return qsTr("Continue with Google")
        if (step === "gmailPassword") return problemKind === "password" && !sendingProblem ? qsTr("Try again") : qsTr("Continue")
        if (step === "gmailHelp") return qsTr("Open 2\u2011Step Verification")
        if (step === "ownApp") return clientFile === null ? qsTr("Choose the JSON file…")
            : clientFile.ok ? qsTr("Continue with Google") : qsTr("Choose another JSON file…")
        if (step === "gmailCalendar") return refusedBy === "none" && calendarSignIn !== "connected" ? qsTr("Sign in for the calendar")
            : importing ? qsTr("Continue") : qsTr("Go to your mail")
        if (step === "ownAppTesting") return qsTr("Sign in again")
        if (googleState === "refused" || googleState === "refusedAdmin") return qsTr("Use an app password")
        if (googleState === "denied" || googleState === "partial") return qsTr("Sign in again")
        if (inBrowser) return googleError && googleError.state === "duplicate" ? qsTr("Open it") : qsTr("Try again")
        if (step === "microsoftConfirm") return busy === "saving" ? qsTr("Adding…") : qsTr("Add account")
        if (problemKind === "duplicate") return qsTr("Open it")
        if (step === "limits") return qsTr("Continue")
        if (step === "proton") {
            if (bridge === "trust") return qsTr("Trust and connect")
            if (bridge === "notRunning" || bridge === "looking") return qsTr("Try again")
        }
        if (step === "address") {
            if (result === "proton") return found.from === "profile" ? qsTr("Set up Bridge") : qsTr("Use Bridge on this computer")
            if (result === "google") return googleSignIn ? qsTr("Continue with Google") : qsTr("Continue")
            if (result === "microsoft") return qsTr("Continue with Microsoft")
            if (result === "notFound") return qsTr("Type settings")
            if (result === "unverified" && !confirmed) return qsTr("Use these servers")
            if (!wantsPassword) return qsTr("Continue")
            return ["password", "connect", "offline", "keyring", "failed"].includes(problemKind) ? qsTr("Try again") : qsTr("Continue")
        }
        if (["connect", "offline", "keyring", "failed"].includes(problemKind)) return qsTr("Try again")
        return qsTr("Connect")
    }
    // The primary button runs: Looking…, Connecting…, a calendar check (T3a, T4), Bridge looked for.
    readonly property bool primaryLoading: !connected && (busy === "finding" || connecting || (step === "calendar" && busy === "calendar")
        || (step === "proton" && bridge === "looking") || busy === "client" || calendarSignIn === "waiting")
    readonly property string primaryLoadingText: busy === "finding" || (step === "proton" && bridge === "looking") ? qsTr("Looking…")
        : calendarSignIn === "waiting" ? qsTr("Waiting for Google…") : busy === "client" ? qsTr("Working…") : qsTr("Connecting…")
    readonly property string primaryIcon: connected ? "check"
        : ["gmail", "ownAppTesting"].includes(step) || googleState === "denied" || googleState === "partial"
          || (step === "ownApp" && clientFile?.ok === true) || (step === "gmailCalendar" && primaryText === qsTr("Sign in for the calendar")) ? "google"
        : googleState === "refused" || googleState === "refusedAdmin" ? "lock"
        : step === "gmailHelp" ? "external"
        : step === "ownApp" ? "file"
        : step === "importSignIn" && importKind === "google" ? "google"
        : result === "microsoft" || (step === "importSignIn" && importKind === "microsoft") ? "microsoft" : ""
    readonly property bool primaryEnabled: {
        if (connected) return true
        if (working) return false
        if (problemKind === "duplicate") return true
        if (step === "importChoose") return importCount > 0
        if (step === "importSignIn") return importKind !== "imap" || password !== ""
        if (step === "address") return wantsPassword ? password !== "" : result !== "" || AccountSetup.isAddress(address)
        if (step === "manual") return password !== "" && imapHost.trim() !== "" && smtpHost.trim() !== "" && user.trim() !== ""
        if (step === "gmailPassword") return AccountSetup.isAddress(address) && appPasswordValid
        if (step === "proton" && bridge === "password") return password !== ""
        if (step === "calendar") return calendarKind === "password"
            ? calendarPassword !== "" && (preset !== "" || calendarUser.trim() !== "")
            : calendarKind === "offline" || calendarKind === "other_host" || calendarUrl.trim() !== ""
        return true
    }

    // ---- Actions ----

    // A chooser button. Google and Microsoft sign in in the browser with no lookup; Other provider
    // asks for the address. What was typed and found before stays.
    function pick(key) {
        if (firstRun) Analytics.step("provider_chosen", ({google: "gmail", microsoft: "microsoft"})[key] ?? "imap")
        profile = key === "other" ? "" : key
        problem = null
        switch (key) {
        case "google": openGmail("welcome"); break
        case "microsoft": continueWithMicrosoft(); break
        case "other": step = "address"; break
        case "caldav": addAccountCaldavDialog.openNew(); break
        }
    }

    function back() {
        // A save cannot be stopped half-way; a Google cancel waits for its answer; "Connected"
        // and the first sync close by themselves.
        if (busy === "cancelling" || busy === "saving" || connected || hold !== "") return
        if (step === "calendar") {
            // Skip: the account is saved without a calendar.
            skipCalendar()
            return
        }
        // The pages after an app password or an own app save: the account is in; Esc does
        // nothing.
        if (step === "gmailCalendar" || step === "ownAppTesting") return
        // Cancel stops a lookup or a test; the step stays.
        if (working && !inBrowser && step !== "microsoftConfirm") {
            AccountSetup.cancel()
            lookingHold.stop()
            busy = ""
            return
        }
        problem = null
        switch (step) {
        case "welcome": if (!firstRun) closed(); break
        case "address":
            // What was found goes: the address again (MailOnboard address).
            if (found !== null) forget()
            else {
                profile = ""
                step = "welcome"
            }
            break
        case "manual":
            // An account that needs a check has no sign-in step to go back to: its form is
            // the place to fix it, or Skip.
            if (importing && importCheck !== "") break
            step = importing ? "importSignIn" : "address"
            break
        // The queue goes on only by Continue or Skip; the summary only by Open the inbox.
        case "importSignIn":
        case "importSummary":
            break
        case "importChoose": step = "welcome"; break
        case "proton":
            // In the queue, Bridge's steps go on only by Continue or Skip.
            if (importing) break
            AccountSetup.cancel()
            bridgeCertificate = null
            step = "address"
            break
        case "limits": step = checkStep; break
        case "gmail": backFromGmail(); break
        case "gmailPassword":
            if (working) {
                AccountSetup.cancel()
                busy = ""
                break
            }
            backFromPath()
            break
        case "ownApp": backFromPath(); break
        case "gmailHelp": step = "gmailPassword"; break
        case "google":
        case "microsoft":
            if (googleError) {
                // The sign-in has ended: back to where it started, with no message.
                googleError = null
                step = googleFrom
                break
            }
            // The sign-in may be saving the account already: its signal says how it ended.
            busy = "cancelling"
            MailService.cancelSignIn()
            break
        case "microsoftConfirm":
            // Escape: the sign-in is dropped (nothing was saved) and the step before the
            // browser shows; the browser never opens again.
            MailService.discardMicrosoftSignIn()
            microsoftSignedIn = null
            googleError = null
            step = googleFrom
            break
        }
    }

    function primary() {
        if (step === "gmailPassword" && !primaryEnabled && password !== "") passwordTried = true
        if (!primaryEnabled || connected || hold !== "") return
        switch (step) {
        case "gmail": return continueWithGoogle()
        case "gmailPassword": return connectAppPassword()
        case "gmailHelp": return openUrl(googlePages.twoStep)
        case "ownApp":
            if (clientFile?.ok) return useClientFile()
            return chooseClientFile()
        case "gmailCalendar":
            if (primaryText === qsTr("Sign in for the calendar")) return addCalendar()
            return finishGmail()
        case "ownAppTesting": return signInAgain()
        case "importChoose": return startImport()
        case "importSummary": return openInbox()
        case "importSignIn":
            if (importKind === "google") return continueWithGoogle()
            if (importKind === "microsoft") return continueWithMicrosoft()
            return connect()
        }
        if (googleState === "refused" || googleState === "refusedAdmin") return useAppPassword()
        if (inBrowser) {
            if (!googleError) return
            if (googleError.state === "duplicate") closed()
            else if (step === "microsoft") continueWithMicrosoft()
            else continueWithGoogle()
            return
        }
        if (step === "microsoftConfirm") {
            busy = "saving"
            MailService.confirmMicrosoftAccount()
            return
        }
        if (problemKind === "duplicate") {
            closed()
            return
        }
        if (step === "limits") return afterCheck()
        if (step === "proton") {
            if (bridge === "notRunning") return findBridge()
            if (bridge === "password") {
                problem = null
                bridge = "trust"
                return
            }
            if (bridge === "trust") {
                user = address.trim()
                return connect()
            }
            return
        }
        if (step === "calendar") {
            if (calendarKind === "other_host") return findCalendar(calendarProblem.url, calendarRequest.own)
            if (calendarKind === "password") return findCalendar(calendarRequest.url, true)
            if (calendarKind === "offline" && calendarUrl.trim() === "") return findCalendar(calendarRequest.url, calendarRequest.own)
            return findCalendar(calendarUrl.trim(), calendarRequest.own)
        }
        if (step === "address") {
            switch (result) {
            case "":
                return find()
            case "google":
                profile = "google"
                return googleSignIn ? continueWithGoogle() : openGmail("address")
            case "microsoft":
                profile = "microsoft"
                return continueWithMicrosoft()
            case "notFound":
                return edit()
            case "proton":
                return setUpBridge()
            case "unverified":
                if (!confirmed) {
                    confirmed = true
                    return
                }
            }
        }
        connect()
    }

    function find() {
        if (!AccountSetup.isAddress(address)) {
            problem = { kind: "invalid" }
            addressField.input.forceActiveFocus()
            return
        }
        problem = null
        found = null
        busy = "finding"
        AccountSetup.find(address.trim())
    }

    // The lookup's answer, after the checks have shown for min-spinner (T4).
    function applyFound(answer) {
        lookingHold.stop()
        busy = ""
        if (answer.duplicate) {
            problem = { kind: "duplicate" }
            return
        }
        fill(answer)
        if (step === "gmailPassword") {
            if (hasSettings) connect()
            else problem = { kind: "invalid" }
        } else if (googleAddress) {
            openGmail("address")
        }
    }

    function fill(answer) {
        found = answer
        confirmed = false
        const s = answer.settings
        user = s.user
        imapHost = s.imap.host
        imapPortField.typed = false
        imapSecurity = s.imap.security
        imapPort = s.imap.port
        smtpHost = s.smtp.host
        smtpPortField.typed = false
        smtpSecurity = s.smtp.security
        smtpPort = s.smtp.port
        sentCopy = s.sent_copy
    }

    function settings() {
        const server = (host, port, security) => ({ host: host.trim(), port: port, security: security })
        return {
            imap: server(imapHost, imapPort, imapSecurity),
            smtp: server(smtpHost, smtpPort, smtpSecurity),
            user: user.trim(),
            sent_copy: sentCopy
        }
    }

    // SetupProton: Bridge on this computer, then its password, then its certificate.
    function setUpBridge() {
        bridgeMissingTold = false
        problem = null
        password = ""
        step = "proton"
        findBridge()
    }
    // A certificate seen before is never offered again: the person trusts the one found now.
    function findBridge() {
        bridgeCertificate = null
        bridge = "looking"
        AccountSetup.findBridge(JSON.stringify(settings()))
    }

    function connect() {
        problem = null
        checkStep = step
        busy = "imap"
        AccountSetup.check(JSON.stringify(checkRequest()), sentPassword())
    }
    // Google shows an app password in four groups: the spaces are not part of it.
    function sentPassword() { return checkStep === "gmailPassword" ? appPasswordText : password }
    // What AccountSetup.check gets: the settings, Bridge's certificate the person trusted, and
    // the JMAP server found, tried first (not after the person typed servers by hand).
    function checkRequest() {
        return { address: address.trim(), settings: settings(), fallback_user: found ? found.fallback_user : null,
                 certificate: checkStep === "proton" ? bridgeCertificate : null,
                 jmap: found && found.jmap && checkStep !== "manual" && checkStep !== "proton" ? found.jmap : null }
    }

    // The record AccountSetup.save gets: the passed settings, the profile and the calendar.
    function saveRequest() {
        return {
            address: address.trim(), name: providerName, settings: checked.settings,
            profile: found && found.profile ? found.profile : "generic",
            calendar: calendar ? { home_set: calendar.home_set, discovered: calendar.discovered } : null,
            certificate: checkStep === "proton" ? bridgeCertificate : null,
            jmap: checked.jmap ?? null
        }
    }

    function save() {
        problem = null
        busy = "saving"
        AccountSetup.save(JSON.stringify(saveRequest()), sentPassword(), calendar && calendar.own ? calendarPassword : "")
    }

    // The mail check passed: the calendar next (in place, with the checks), then the save.
    function afterCheck() {
        calendar = null
        mailStep = step
        if (!wantsCalendar) return save()
        calendarProblem = null
        calendarUrl = ""
        calendarUser = checked ? checked.settings.user : ""
        calendarPassword = ""
        findCalendar(null, false)
    }

    // A calendar check: from the address (url null), a typed address or a host the person said
    // yes to; with the mail password, or the calendar's own (`own`).
    function findCalendar(url, own) {
        calendarRequest = { url: url, own: own }
        busy = "calendar"
        const customUser = own && calendarUser.trim() !== "" && calendarUser.trim() !== checked.settings.user
        const request = {
            address: address.trim(),
            user: customUser ? calendarUser.trim() : checked.settings.user,
            custom_user: customUser,
            profile: found.profile,
            url: url
        }
        AccountSetup.findCalendar(JSON.stringify(request), own ? calendarPassword : password)
    }

    // Skip: the account without a calendar.
    function skipCalendar() {
        if (busy === "calendar") AccountSetup.cancel()
        busy = ""
        calendar = null
        save()
    }

    // Edit, Type settings and the banners' Edit: the server form, with the field the problem is
    // about.
    function edit() {
        if (!hasSettings) {
            problem = { kind: "invalid" }
            return
        }
        focusSmtp = sendingProblem
        if (problemKind !== "not_found") problem = null
        step = "manual"
        Qt.callLater(focusStep)
    }
    // The server form focuses the sending server when the problem is about it.
    property bool focusSmtp: false

    // "Continue with Google": the keyring first (F12), so the browser never opens for a
    // sign-in that cannot be kept.
    function continueWithGoogle() {
        startBrowserSignIn("google")
    }

    // "Continue with Microsoft": the same keyring check, then the browser sign-in and
    // "Add this account?".
    function continueWithMicrosoft() {
        startBrowserSignIn("microsoft")
    }

    function startBrowserSignIn(issuer) {
        if (!inBrowser && step !== "microsoftConfirm") googleFrom = step
        browserIssuer = issuer
        problem = null
        googleError = null
        googleBlocked = false
        blockDue = false
        browserSince = 0
        showDetails = false
        microsoftSignedIn = null
        if (issuer === "google") {
            refusedBy = noRefusal
            lastRefusal = null
        }
        busy = "keyring"
        AccountSetup.checkKeyring()
    }

    // "Use another account" on "Add this account?": the sign-in is dropped (nothing was saved)
    // and a new one starts, where the person picks another account.
    function useAnotherAccount() {
        if (busy === "saving") return
        MailService.discardMicrosoftSignIn()
        continueWithMicrosoft()
    }

    // The Gmail page, from the chooser (`welcome`) or a typed Google address (`address`). While
    // the Google sign-in is off, the app password page in its place.
    function openGmail(from) {
        gmailFrom = from
        profile = "google"
        problem = null
        if (googleSignIn) {
            step = "gmail"
            return
        }
        password = ""
        passwordTried = false
        step = "gmailPassword"
    }
    // Back from the first page of the Gmail flow: to the import's sign-in, the address step or
    // the chooser. In the import, the app password page is the first page while the sign-in is off.
    function backFromGmail() {
        if (importing) {
            if (googleSignIn) step = "importSignIn"
        } else if (gmailFrom === "address") {
            // The address step, with the address kept; Continue looks it up again.
            found = null
            step = "address"
        } else {
            profile = ""
            step = "welcome"
        }
    }

    // Leaves a page of the Gmail flow for another path. A refusal page stays the place to go
    // back to; a sign-in that still waits ends, so it cannot add the account behind this page.
    function leaveForPath() {
        if (step === "google" && !googleError) MailService.cancelSignIn()
        if (googleState === "refused" || googleState === "refusedAdmin") lastRefusal = googleError
        googleError = null
        googleBlocked = false
        busy = ""
        problem = null
    }

    // "Use an app password": the app password page, with the typed address.
    function useAppPassword() {
        leaveForPath()
        password = ""
        passwordTried = false
        step = "gmailPassword"
    }

    // "Use your own Google app". From the calendar page after an app password save, it adds
    // only the calendar to that account.
    function useOwnApp() {
        ownForCalendar = step === "gmailCalendar"
        leaveForPath()
        clientFileUrl = ""
        clientFile = null
        ownSteps = false
        step = "ownApp"
    }

    // Back from the app password or the own app page: to the page that offered it. After a
    // refusal that is the refusal page, never the Gmail page whose sign-in failed.
    function backFromPath() {
        problem = null
        if (ownForCalendar) {
            ownForCalendar = false
            step = "gmailCalendar"
        } else if (refusedBy !== "none" && lastRefusal && step !== googleFrom) {
            // The refusal page, unless this page started that sign-in: then its Back would
            // come here again.
            googleError = lastRefusal
            step = "google"
        } else if (googleSignIn) {
            step = importing ? "importSignIn" : "gmail"
        } else if (step === "ownApp") {
            // The own app's link is on the app password page, the first page while the
            // sign-in is off.
            step = "gmailPassword"
        } else {
            backFromGmail()
        }
    }

    // The app password's Continue: the Gmail servers for the address (a lookup when the address
    // changed), then the usual check and save.
    function connectAppPassword() {
        if (found && found.address === address.trim() && hasSettings) return connect()
        find()
    }

    // The account the app password saved, without its calendar: the first sync, or the app.
    function finishGmail() {
        if (calendarSignIn === "waiting") AccountSetup.cancelGoogleCalendar()
        calendarSignIn = ""
        accountIn(addedName, [], address.trim())
    }

    // "Sign in for the calendar": a Google sign-in for the saved account's calendar only.
    function addCalendar() {
        calendarSignIn = "waiting"
        calendarSignInText = ""
        AccountSetup.addGoogleCalendar(savedAccount.id)
    }

    // The own app's file: read it (nothing is kept until Continue).
    function readClientFile(url) {
        clientFileUrl = url
        busy = "client"
        AccountSetup.readGoogleClient(url)
    }
    // Continue with Google: the file's client is kept, then the sign-in (or the calendar only).
    function useClientFile() {
        busy = "client"
        AccountSetup.saveGoogleClient(clientFileUrl)
    }

    // "Sign in again" after the own app is published: a new grant for the same account.
    function signInAgain() {
        googleFrom = "ownAppTesting"
        browserIssuer = "google"
        googleError = null
        googleUrl = ""
        step = "google"
        MailService.reconnectAccount(testingAccount)
    }

    // Google answered while the browser had the focus: the window comes to the front, and the
    // next page waits until the window is active.
    function whenActive(answer) {
        raiseWindow()
        if (windowActive) answer()
        else pendingAnswer = answer
    }
    onWindowActiveChanged: {
        if (!windowActive) return
        if (pendingAnswer) {
            const answer = pendingAnswer
            pendingAnswer = null
            answer()
        }
        // Back from the browser with no answer: it may show "Access blocked".
        if (waitingForGoogle && (blockDue || (browserSince > 0 && Date.now() - browserSince >= returnAfter)))
            googleBlocked = true
    }
    readonly property bool waitingForGoogle: step === "google" && browserIssuer === "google" && googleError === null
        && busy === "" && pendingAnswer === null
    Timer {
        running: root.waitingForGoogle
        interval: root.blockedAfter
        onTriggered: {
            root.blockDue = true
            if (root.windowActive) root.googleBlocked = true
        }
    }

    // T7: "Connected" holds for min-spinner, then the dialog closes into the app.
    property string addedName: ""
    Timer {
        id: connectedHold
        interval: Theme.timing.minSpinner
        onTriggered: root.accountIn(root.addedName, root.calendar ? root.calendar.calendars : [], root.address.trim())
    }
    // An account is saved: the next account of the import, the first sync, or the app.
    function accountIn(name, calendars, address) {
        if (importing) return importNext({ done: true, name: name, calendars: calendars, saved: address })
        if (onboarding) holdFirstSync(name, address)
        else added(name, calendars)
    }
    function handOff() {
        added(addedName, calendar ? calendar.calendars : [])
    }

    // ---- First-run: the first sync and done ----

    // syncing (the newest mail comes in) | done (the success sequence) | "": no hold.
    property string hold: ""
    // The address the done line names.
    property string addedAddress: ""
    // The longest "Getting your mail" waits before done (a big or slow first sync goes on in the
    // inbox), and the shortest it shows.
    property int syncWaitMax: 15000
    property int syncShowMin: 1000
    // Main keeps the page while it may still add the first account: AccountSetup's `needed`
    // turns false when the account is saved, before the flow here ends.
    readonly property bool keepOpen: connected || hold !== "" || inBrowser || step === "microsoftConfirm"
        || step === "gmailCalendar" || step === "ownAppTesting" || (step === "ownApp" && ownForCalendar)
        || importing || step === "importSummary"

    function holdFirstSync(name, address) {
        addedName = name
        addedAddress = address
        waitedEnough = false
        shownEnough = false
        hold = "syncing"
        syncCap.restart()
        syncMin.restart()
        settleSync()
    }
    // Each account's sync state ({ name, state }) while the page holds; a test sets its own.
    property var accountStates: hold === "" ? [] : JSON.parse(MailService.accountStatesJson)
    // The new account's sync state ({ state }) and its first sync's count ({ messages }).
    readonly property var heldState: accountStates.find(a => a.name === addedName) ?? null
    readonly property var heldProgress: hold === "" ? null
        : JSON.parse(AccountSetup.syncing).find(a => a.name === addedName) ?? null
    onHeldStateChanged: settleSync()
    onHeldProgressChanged: settleSync()
    property bool waitedEnough: false
    property bool shownEnough: false
    Timer { id: syncCap; interval: root.syncWaitMax; onTriggered: { root.waitedEnough = true; root.settleSync() } }
    Timer { id: syncMin; interval: root.syncShowMin; onTriggered: { root.shownEnough = true; root.settleSync() } }
    // Once: the page goes on showing while Main fades it out.
    property bool handedOff: false
    function toInbox() {
        if (handedOff) return
        handedOff = true
        handOff()
    }
    // Done when the newest mail is in, the first sync ended, or it took long enough. An account
    // that cannot sync goes to the inbox at once: its banner says why.
    function settleSync() {
        if (hold !== "syncing" || handedOff) return
        const state = heldState ? heldState.state : ""
        if (["offline", "signIn", "blocked", "busy", "failed"].includes(state)) return toInbox()
        const mailIn = (heldProgress ? heldProgress.messages : 0) > 0
        if (waitedEnough || (shownEnough && (mailIn || state === "idle"))) {
            hold = "done"
            if (Theme.motionScale === 0) toInbox()
        }
    }
    // 0-1700 ms: the scene's done sequence (the words rise at 600 ms). 1900 ms: the column fades
    // out (ease-exit); 2000 ms: the inbox takes the window (artboard CalendarOnboard's timings).
    SequentialAnimation {
        running: root.hold === "done" && Theme.motionScale > 0
        PauseAnimation { duration: 1900 * Theme.motionScale }
        ScriptAction { script: scenePage.leave() }
        PauseAnimation { duration: 100 * Theme.motionScale }
        ScriptAction { script: root.toInbox() }
    }

    Connections {
        target: AccountSetup
        function onFound(json) {
            const answer = JSON.parse(json)
            const wait = root.lookingShown ? root.lookingSince + Theme.timing.minSpinner - Date.now() : 0
            if (wait > 0 && root.busy === "finding") {
                root.pendingFound = answer
                lookingHold.interval = wait
                lookingHold.restart()
                return
            }
            root.applyFound(answer)
        }
        function onStage(side) { root.busy = side }
        function onBridgeFound(json) {
            if (root.step !== "proton" || root.bridge !== "looking") return
            const answer = JSON.parse(json)
            root.bridgeCertificate = answer.ok ? { fingerprint: answer.fingerprint, valid_from: answer.valid_from } : null
            root.bridge = answer.ok ? "password" : "notRunning"
            Qt.callLater(root.focusStep)
        }
        function onChecked(json) {
            const answer = JSON.parse(json)
            if (!answer.ok && root.step === "proton") {
                root.busy = ""
                if (answer.kind === "password") {
                    root.problem = answer
                    root.bridge = "password"
                } else if (answer.kind === "certificate" && answer.reason === "changed") {
                    // Bridge shows another certificate now: the person sees that one.
                    root.problem = null
                    root.findBridge()
                } else if (answer.kind === "connect" || answer.kind === "offline") {
                    root.problem = null
                    root.bridge = "notRunning"
                } else {
                    root.problem = answer
                }
                return
            }
            if (!answer.ok) {
                root.busy = ""
                root.problem = answer
                if (answer.kind === "not_found") root.edit()
                return
            }
            root.checked = answer
            root.user = answer.settings.user
            root.sentCopy = answer.settings.sent_copy
            if (!answer.can_move || !answer.has_archive) {
                root.busy = ""
                root.step = "limits"
            } else {
                // The calendar check or the save takes over the busy state (T7).
                root.afterCheck()
            }
        }
        function onCalendarFound(json) {
            if (root.busy !== "calendar") return
            root.busy = ""
            const answer = JSON.parse(json)
            if (answer.ok) {
                root.calendar = Object.assign(answer, { own: root.calendarRequest.own })
                root.save()
                return
            }
            root.calendarProblem = answer
            root.step = "calendar"
            Qt.callLater(root.focusStep)
        }
        function onSaved(json) {
            root.busy = ""
            const answer = JSON.parse(json)
            if (answer.ok) {
                root.addedName = answer.name
                if (root.checkStep === "gmailPassword") {
                    // The calendar needs the Google sign-in: the page after the save says so.
                    root.savedAccount = { id: answer.id, name: answer.name }
                    root.calendarSignIn = ""
                    root.step = "gmailCalendar"
                    return
                }
                root.connected = true
                connectedHold.restart()
                return
            }
            // The mail step shows why, with Try again.
            if (root.step === "calendar") root.step = root.mailStep
            root.problem = { kind: answer.kind }
        }
        function onKeyringChecked(ready) {
            if (root.busy !== "keyring") return
            root.busy = ""
            if (!ready) {
                if (root.inBrowser)
                    root.googleError = { state: "keyring", text: root.keyringText, details: "" }
                else
                    root.problem = { kind: "keyring" }
                return
            }
            root.googleUrl = ""
            root.step = root.browserIssuer
            const hint = AccountSetup.isAddress(root.address) ? root.address.trim() : ""
            if (root.browserIssuer === "microsoft") MailService.addMicrosoftAccount(hint)
            else MailService.addGmailAccount(hint)
        }
    }

    // The own app's client file, and the calendar sign-in after an app password save.
    Connections {
        target: AccountSetup
        function onGoogleClientRead(json) {
            if (root.step !== "ownApp" || root.busy !== "client") return
            const answer = JSON.parse(json)
            // The portal had the focus: the card changes when the window is active again.
            root.whenActive(() => {
                root.busy = ""
                root.clientFile = answer
                root.ownSteps = false
                Qt.callLater(root.focusStep)
            })
        }
        function onGoogleClientSaved(json) {
            if (root.step !== "ownApp" || root.busy !== "client") return
            root.busy = ""
            const answer = JSON.parse(json)
            if (!answer.ok) {
                root.clientFile = answer
                return
            }
            if (root.ownForCalendar) {
                root.ownForCalendar = false
                root.step = "gmailCalendar"
                root.addCalendar()
            } else {
                root.continueWithGoogle()
            }
        }
        function onCalendarSignIn(state, text, url) {
            if (root.step !== "gmailCalendar" || root.calendarSignIn !== "waiting") return
            if (state === "browser") {
                root.openUrl(url)
                return
            }
            root.whenActive(() => {
                root.calendarSignIn = state === "connected" ? "connected" : state === "cancelled" ? "" : "failed"
                root.calendarSignInText = text
                Qt.callLater(root.focusStep)
            })
        }
    }

    // The browser sign-in for "Continue with Google" (`account` -1 is a new account, or the
    // own app's account that signs in again). `done` says "<name> added"; any other end shows
    // its page with the next step.
    Connections {
        target: MailService
        function onGoogleSignIn(account, state, text, url, details) {
            if (account !== (root.googleFrom === "ownAppTesting" ? root.testingAccount : -1) || root.step !== "google") return
            if (state === "browser") {
                root.googleUrl = url
                root.browserSince = Date.now()
                root.openUrl(url)
                return
            }
            if (state === "waiting") return
            root.busy = ""
            if (state === "cancelled" || state === "replaced") {
                // The person asked for it: no message (G4).
                root.step = root.googleFrom
                return
            }
            root.whenActive(() => root.googleAnswered(state, text, details))
        }

        // "Continue with Microsoft" (`account` -1 is a new account). `signedIn` shows
        // "Add this account?"; `done` (after "Add account") says "<name> added"; any other end
        // shows Microsoft's words on the waiting card.
        function onMicrosoftSignIn(account, state, json) {
            if (account !== -1 || (root.step !== "microsoft" && root.step !== "microsoftConfirm")) return
            const step = JSON.parse(json)
            if (state === "browser") {
                root.googleUrl = step.url
                root.openUrl(step.url)
                return
            }
            if (state === "waiting") return
            root.busy = ""
            if (state === "signedIn") {
                root.microsoftSignedIn = step
                root.step = "microsoftConfirm"
            } else if (state === "done") {
                const name = step.text.endsWith(" added") ? step.text.slice(0, -" added".length) : "Microsoft"
                root.accountIn(name, [], root.microsoftSignedIn ? root.microsoftSignedIn.address : name)
                AccountSetup.refresh()
            } else if (state === "cancelled" || state === "replaced") {
                root.step = root.googleFrom
            } else if (state === "duplicate" && root.importing) {
                root.skipImport(root.signedInAlreadyIn)
            } else {
                // An error of the save comes back on the waiting card, with Try again.
                root.step = "microsoft"
                root.googleError = { state: state, text: step.text, details: step.details }
                root.showDetails = false
            }
        }
    }

    // How a Google sign-in ended, once the window is active.
    function googleAnswered(state, text, details) {
        if (step !== "google") return
        if (state === "done") {
            // Saved first, as on the IMAP path: refresh() can close this screen. A Gmail
            // account's name is its address.
            const name = text.endsWith(" added") ? text.slice(0, -" added".length)
                : text.endsWith(" is signed in again") ? text.slice(0, -" is signed in again".length) : "Gmail"
            const signedIn = details !== "" ? JSON.parse(details) : { id: -1, ends: null }
            if (googleFrom !== "ownAppTesting") AccountSetup.refresh()
            // An own app in Testing: Google ends this sign-in in 7 days.
            if (signedIn.ends) {
                addedName = name
                testingAccount = signedIn.id
                testingEnds = signedIn.ends
                step = "ownAppTesting"
                return
            }
            if (googleFrom === "ownAppTesting") {
                finishOwnApp(name)
                return
            }
            accountIn(name, [], name)
            return
        }
        if (state === "duplicate" && importing) return skipImport(signedInAlreadyIn)
        // refused, refusedAdmin, denied, partial, wrongAccount, duplicate, timedOut, noClient,
        // badClient, offline, keyring, failed: the page shows it with its next step.
        if (state === "refused") refusedBy = "limit"
        else if (state === "refusedAdmin") refusedBy = "admin"
        googleError = { state: state, text: text, details: details }
        googleBlocked = false
        showDetails = false
    }
    // The own app's account after Testing: the first sync, or the app.
    function finishOwnApp(name) {
        accountIn(name, [], name)
    }

    // The address stays editable: a change removes what was found for the old one (T5), and
    // Continue comes back.
    onAddressChanged: if (step === "address" && !working) forget()
    function forget() {
        found = null
        checked = null
        confirmed = false
        password = ""
        problem = null
    }
    // While Hyperbox connects, every field is read-only: focus leaves the field, so none looks
    // editable (Esc still cancels, a refused password focuses its field again).
    readonly property bool locked: connecting || connected
    onLockedChanged: if (locked) forceActiveFocus()
    onImapSecurityChanged: if (!imapPortField.typed) imapPort = imapSecurity === "tls" ? 993 : 143
    onSmtpSecurityChanged: if (!smtpPortField.typed) smtpPort = smtpSecurity === "tls" ? 465 : 587
    // Each step shows with focus on its first field, or on its primary action; a refused
    // password is selected.
    function focusStep() {
        if (locked) return
        const reason = keyArrival ? Qt.TabFocusReason : Qt.OtherFocusReason
        switch (shownView) {
        case "welcome": root.googleButton.forceActiveFocus(); break
        case "waiting": sceneCancel.forceActiveFocus(reason); break
        case "gmail":
        case "gmailHelp":
        case "gmailCalendar":
        case "ownAppTesting":
            primaryButton.forceActiveFocus(reason)
            break
        case "ownApp":
            if (!stepsToggle.activeFocus) primaryButton.forceActiveFocus(reason)
            break
        case "gmailPassword":
            if (problemKind === "password") {
                passwordField.input.forceActiveFocus()
                passwordField.input.selectAll()
            } else if (AccountSetup.isAddress(address)) passwordField.input.forceActiveFocus()
            else addressField.input.forceActiveFocus()
            break
        case "address": if (!working) addressField.input.forceActiveFocus(); break
        case "password":
            passwordField.input.forceActiveFocus()
            if (problemKind === "password") passwordField.input.selectAll()
            break
        case "importSignIn":
            if (importKind !== "imap") primaryButton.forceActiveFocus(reason)
            else {
                passwordField.input.forceActiveFocus()
                if (problemKind === "password") passwordField.input.selectAll()
            }
            break
        case "importChoose":
            if (importCount > 0) primaryButton.forceActiveFocus(reason)
            else importList.focusFirst(reason)
            break
        case "importSummary": primaryButton.forceActiveFocus(reason); break
        case "manual":
            if (!imapHostField.input.activeFocus && !smtpHostField.input.activeFocus)
                (focusSmtp ? smtpHostField : imapHostField).input.forceActiveFocus()
            focusSmtp = false
            break
        case "proton":
            if (bridge === "password") {
                bridgePasswordField.input.forceActiveFocus()
                if (problemKind === "password") bridgePasswordField.input.selectAll()
            } else if (bridge === "looking") (backButton.visible ? backButton : importSkipButton).forceActiveFocus()
            else primaryButton.forceActiveFocus()
            break
        case "found":
        case "trust":
        case "limits":
        case "confirm": primaryButton.forceActiveFocus(); break
        case "browserError": (primaryButton.visible ? primaryButton : backButton).forceActiveFocus(reason); break
        case "calendar":
            if (calendarKind === "password") calendarPasswordField.input.forceActiveFocus()
            else if (calendarAddressCard) calendarUrlField.input.forceActiveFocus()
            else if (calendarKind === "other_host") primaryButton.forceActiveFocus()
            break
        }
    }
    // The other mail apps' accounts, looked for again each time the chooser shows (an account
    // added since then is no longer offered).
    Connections {
        target: Migrate
        function onScanned(json) { root.mailApps = JSON.parse(json) }
    }
    Component.onCompleted: {
        Migrate.scan()
        if (firstRun) Analytics.step("started", "")
        Analytics.setupPage(step, usageProvider, firstRun)
        onboarding = firstRun
        resizing.start()
        show()
    }

    // Esc never saves: on a calendar card it does nothing (Skip saves the account).
    Keys.onEscapePressed: if (step !== "calendar" && !addAccountCaldavDialog.open) {
        keyArrival = true
        back()
    }
    Keys.onReturnPressed: enter()
    Keys.onEnterPressed: enter()
    function enter() {
        if (step === "welcome") return
        keyArrival = true
        // The step toggle and the quiet links run their own action.
        if (Window.activeFocusItem && Window.activeFocusItem.ownEnter) return Window.activeFocusItem.clicked()
        primary()
    }

    // T4: the checks show only after delay-spinner (a known domain answers before it), then for
    // at least min-spinner.
    property bool lookingShown: false
    property double lookingSince: 0
    property var pendingFound: null
    Timer {
        running: root.busy === "finding" && !root.lookingShown
        interval: Theme.timing.delaySpinner
        onTriggered: {
            root.lookingSince = Date.now()
            root.lookingShown = true
        }
    }
    Timer {
        id: lookingHold
        onTriggered: root.applyFound(root.pendingFound)
    }
    onBusyChanged: if (busy !== "finding") lookingShown = false
    // SetupProton notRunning: Hyperbox looks for Bridge again every few seconds.
    Timer {
        running: root.step === "proton" && root.bridge === "notRunning" && !root.working
        interval: root.bridgeRetryAfter
        repeat: true
        onTriggered: root.findBridge()
    }

    // Usage data (docs/adr/0026): each setup page that shows and each problem it shows, by kind
    // only, so the drop-off between "provider chosen" and "signed in" has a reason.
    readonly property string usageProvider: usageBrand(profile !== "" ? profile : found?.profile ?? "")
    function usageBrand(p) { return p === "google" ? "gmail" : !p || p === "generic" ? "imap" : p }
    // "Other provider" knows the account's kind (iCloud, Fastmail, Proton...) only when the
    // address lookup answers: the first answer of the first run goes as `provider_found`.
    property bool brandTold: false
    onFoundChanged: {
        if (firstRun && found && profile === "" && !brandTold) {
            brandTold = true
            Analytics.step("provider_found", usageBrand(found.profile))
        }
    }
    function setupFailed(kind, side) {
        Analytics.setupFailed(step, kind, side ?? "", usageProvider, firstRun)
    }
    onStepChanged: {
        if (step === "welcome") Migrate.scan()
        Analytics.setupPage(step, usageProvider, firstRun)
    }
    onProblemChanged: if (problem?.kind) setupFailed(problem.kind, problem.side)
    onCalendarProblemChanged: if (calendarProblem) setupFailed(calendarProblem.kind)
    onClientFileChanged: if (clientFile && !clientFile.ok) setupFailed(clientFile.kind)
    onCalendarSignInChanged: if (calendarSignIn === "failed") setupFailed("failed")
    // A refusal page shown again from the app password or own app path is not a new refusal.
    onGoogleErrorChanged: if (googleError && googleError !== lastRefusal) setupFailed(googleError.state)
    onGoogleBlockedChanged: if (googleBlocked) setupFailed("googleBlocked")
    // Bridge is looked for again every few seconds: one event per visit of the page.
    property bool bridgeMissingTold: false
    onBridgeChanged: {
        if (bridge !== "notRunning" || bridgeMissingTold) return
        bridgeMissingTold = true
        setupFailed("bridgeNotRunning")
    }

    // ---- Parts ----

    // The status line of a passed test with a limit (ImapLimits; .hb-sync as a row).
    component StatusCard: T.Control {
        id: status
        property string title
        property string detail

        implicitWidth: Math.round(implicitContentWidth + leftPadding + rightPadding)
        implicitHeight: Math.round(implicitContentHeight + topPadding + bottomPadding)
        topPadding: 12
        bottomPadding: 12
        leftPadding: 14
        rightPadding: 14
        Accessible.role: Accessible.StatusBar
        Accessible.name: title

        background: Surface {
            level: Theme.shadow.card
            radius: Theme.radiusLg
            color: Theme.surfaceCard
        }
        contentItem: RowLayout {
            spacing: 10
            Icon { name: "check"; size: 16; color: Theme.fgMuted }
            ColumnLayout {
                Layout.fillWidth: true
                Layout.minimumWidth: 0
                spacing: 2
                Label {
                    Layout.fillWidth: true
                    style: Theme.text.labelSm
                    elide: Text.ElideRight
                    text: status.title
                }
                Label {
                    Layout.fillWidth: true
                    style: Theme.text.caption
                    color: Theme.fgMuted
                    elide: Text.ElideRight
                    text: status.detail
                }
            }
        }
    }

    // ---- The page (artboard MailOnboard) ----

    // What the page shows under the scene: welcome | waiting (the browser is open) | browserError |
    // address | looking (the lookup's checks) | found | password | checking (the mail check, the
    // calendar check and the save) | manual | proton | trust | limits | confirm | calendar |
    // syncing | done | gmail | gmailPassword | gmailHelp | ownApp | gmailCalendar | ownAppTesting |
    // importChoose | importSignIn | importSummary.
    readonly property string view: {
        if (hold !== "") return hold
        if (step === "welcome") return "welcome"
        if (step === "importChoose" || step === "importSummary") return step
        if (inBrowser) return googleError ? "browserError" : "waiting"
        if (step === "microsoftConfirm") return "confirm"
        if (step === "calendar") return "calendar"
        if (connecting || connected) return "checking"
        if (["gmail", "gmailPassword", "gmailHelp", "ownApp", "gmailCalendar", "ownAppTesting"].includes(step)) return step
        switch (step) {
        case "address":
            if (busy === "finding" && lookingShown) return "looking"
            return result === "" ? "address" : wantsPassword ? "password" : "found"
        case "proton": return bridge === "trust" ? "trust" : "proton"
        default: return step // manual | limits | importSignIn
        }
    }
    // A change of this key cross-fades the words and the slot. Everything else (a banner, a field
    // error, a check that ends, Bridge found not running again) changes in place.
    readonly property string viewKey: view + "/" + (view === "found" ? result
        : view === "proton" ? (bridge === "password" ? "password" : "setup")
        : view === "calendar" ? (calendarAddressCard ? "address" : calendarKind)
        : view === "browserError" && googleRefusal ? googleState : "")
        + (importing ? "/" + importIndex : "")

    readonly property string chooserBody: qsTr("Read Gmail, Outlook, iCloud and all your other mail in one fast inbox.")
    // The day Google ends the own app's sign-in, from Google's answer: "9 December".
    readonly property string testingDate: testingEnds > 0
        ? Qt.formatDate(new Date(testingEnds), "d MMMM").replace(" ", "\u00a0") : ""
    readonly property string browserBody: browserIssuer === "microsoft"
        ? qsTr("Sign in to Microsoft, then come back.") : qsTr("Sign in to Google, then come back.")
    // The title and the line under the scene.
    readonly property var words: {
        switch (view) {
        case "welcome": return [firstRun ? qsTr("Add your first account") : qsTr("Add another account"), chooserBody]
        case "waiting": return [qsTr("Continue in your browser"), browserBody]
        case "browserError":
            switch (googleState) {
            case "refused":
            case "refusedAdmin": return [qsTr("Google did not let Hyperbox sign in"), qsTr("Nothing was added to Hyperbox.")]
            case "denied": return [qsTr("Google did not give Hyperbox access"), qsTr("Nothing was added to Hyperbox.")]
            case "partial": return [qsTr("Hyperbox needs access to mail"), AccountSetup.isAddress(address) ? address.trim() : qsTr("Nothing was added to Hyperbox.")]
            default: return [qsTr("Continue in your browser"), browserBody]
            }
        case "gmail": return [qsTr("Sign in with Google"), gmailFrom !== "address" ? qsTr("One sign-in in your browser gives mail and calendar.")
            : workspace ? qsTr("%1 uses Google Workspace.").arg(domain) : qsTr("Sign in as %1 in your browser.").arg(address.trim())]
        case "gmailPassword": return [qsTr("Sign in with an app password"), qsTr("App passwords need 2\u2011Step Verification.")]
        case "gmailHelp": return [qsTr("Google shows no App passwords page"), address.trim()]
        case "ownApp": return [qsTr("Use your own Google app"), qsTr("Google’s limit for apps in review does not matter for an app with one user. Google still shows its warning once.")]
        case "gmailCalendar": return refusedBy === "none" && calendarSignIn !== "connected"
            ? [qsTr("Add your calendar?"), qsTr("%1 is connected.").arg(address.trim())]
            : [qsTr("Gmail is connected"), address.trim()]
        case "ownAppTesting": return [qsTr("Your Google app is in Testing"), qsTr("Google ends the sign-in of %1 on %2.").arg(addedName).arg(testingDate)]
        case "address": return [qsTr("Your email address"), qsTr("Hyperbox finds the settings of your provider.")]
        case "looking": return [qsTr("Looking for your provider"), address.trim()]
        case "found": return [foundInfo ? foundInfo.title : "", address.trim()]
        case "password": return [qsTr("Sign in to %1").arg(providerName), address.trim()]
        case "checking": return [qsTr("Connecting to %1").arg(providerName), address.trim()]
        case "manual": return [qsTr("Server settings"), found && found.source !== "none"
            ? qsTr("Check the settings for %1. Your provider’s help pages list them.").arg(domain)
            : qsTr("Hyperbox found no settings for %1. Your provider’s help pages list them.").arg(domain)]
        case "proton": return [qsTr("Add Proton Mail"), qsTr("Proton encrypts your mail, so mail apps read it through Proton Mail Bridge, an app from Proton on this computer.")]
        case "trust": return [qsTr("Trust the Bridge certificate"), qsTr("Bridge makes its own certificate, so no authority can vouch for it. Hyperbox trusts it for Bridge on this computer only, and stops if it ever changes.")]
        case "limits": return [qsTr("Almost ready"), qsTr("The connection works. One thing to know first.")]
        case "confirm": return [qsTr("Add this account?"), qsTr("Microsoft signed you in as %1.").arg(microsoftSignedIn ? microsoftSignedIn.address : "")]
        case "calendar": return [calendarTitle, calendarBody]
        case "syncing": return [qsTr("Getting your mail"), qsTr("Your newest mail comes first.")]
        case "done": return [qsTr("Your inbox is ready"), qsTr("%1 is on this computer.").arg(addedAddress)]
        case "importChoose": return [qsTr("Add your accounts"), importAppNames.length === 1
            ? qsTr("From %1 on this computer.").arg(importAppNames[0]) : qsTr("From the mail apps on this computer.")]
        case "importSignIn": return [qsTr("Sign in to %1").arg(address.trim()),
            qsTr("Account %1 of %2 from %3").arg(importIndex + 1).arg(importQueue.length).arg(importApp)]
        case "importSummary": return [qsTr("Your accounts are here"), importDone === 1
            ? qsTr("1 account came in. Its mail syncs from the server.")
            : qsTr("%1 accounts came in. Their mail syncs from the server.").arg(importDone)]
        default: return ["", ""]
        }
    }

    // What is on show: the last view until the fade-out ends, then the new one. The words keep
    // up with their view while no fade runs.
    property string shownView: ""
    property string shownKey: ""
    property var shownWords: ["", ""]
    // The view on show is the current one and no fade runs.
    readonly property bool settled: shownKey === viewKey && !scenePage.stepFading
    // The found card keeps its last words while it fades out.
    property var shownFound: null
    onFoundInfoChanged: if (foundInfo) shownFound = foundInfo
    onViewKeyChanged: if (shownKey !== "") scenePage.changeStep()
    onWordsChanged: if (!scenePage.stepFading && view === shownView) shownWords = words
    // A refused password in the view on show: its field again, the password selected.
    onProblemKindChanged: if (problemKind === "password" && settled) Qt.callLater(focusStep)
    function show() {
        shownView = view
        shownKey = viewKey
        shownWords = words
        scenePage.contentY = 0
        Qt.callLater(() => {
            focusStep()
            keyArrival = false
        })
    }

    // The scene follows the step: the stream on the chooser; cards at rest while the person types
    // or reads; dashes march while Hyperbox checks or the browser is open; the fast stream while
    // the first mail comes in; then done.
    readonly property string sceneMode: hold !== "" ? hold
        : view === "welcome" ? "idle"
        : view === "waiting" || view === "looking" || view === "checking" || working
          || (step === "proton" && bridge === "looking") ? "waiting" : "rest"
    // A tall step (server settings, Proton Mail Bridge) makes the scene compact, so the column fits.
    // It follows the step on show, not the live one: the scene resizes at the swap, with the new
    // step and the column's move, as one motion. Keyed to the live step, Back from server settings
    // grew the scene under the old form, the column slid up, then down again with the new step.
    // The checks that start from such a step keep it compact: the form comes back if they fail.
    readonly property bool compactScene: hold === "" && (["manual", "proton", "trust", "gmailPassword", "gmailHelp", "ownApp", "gmailCalendar", "ownAppTesting", "importChoose"].includes(shownView)
        || shownView === "checking" && (step === "manual" || step === "proton" || step === "gmailPassword"))
    property real sceneSize: compactScene ? 120 : 200
    Behavior on sceneSize {
        NumberAnimation {
            duration: Theme.duration.slow * Theme.motionScale
            easing.type: Easing.BezierSpline; easing.bezierCurve: Theme.easing.standard
        }
    }

    // The chooser's column sits a little above the middle of the free space: 2 parts above, 3
    // below, as CSS flex shares it (Qt's stretch factors would share only what is left after each
    // gap's minimum). Every later step keeps that top, so the scene never moves; a step too tall
    // to end 48 px above the window's bottom moves up only as far as necessary, eased over
    // duration-slow. A window resize moves it at once.
    property real restHeight: 0
    // The chooser's height, with the found card at its end size while it unfolds: the column
    // moves once, with the card, not on each frame of it.
    function keepRest() {
        if (shownView !== "welcome" || scenePage.stepFading) return
        restHeight = scenePage.column.implicitHeight
            + ((importOffered ? 1 : 0) - importReveal) * (importCard.implicitHeight + 12)
    }
    onImportOfferedChanged: keepRest()
    // The column's height with the scene at its target size, so the column aims at its end place
    // while the scene resizes, instead of chasing its height on every frame.
    readonly property real settledHeight: scenePage.column.implicitHeight
        - Math.round(sceneSize * 182 / 160) + Math.round((compactScene ? 120 : 200) * 182 / 160)
    readonly property real columnTop: {
        const rest = 0.4 * (scenePage.height - (restHeight > 0 ? restHeight : settledHeight))
        // The own app's guide grows down in place ("Show all steps"): the page scrolls instead.
        if (shownView === "ownApp") return Math.max(Theme.space6, rest)
        return Math.max(Theme.space6, Math.min(rest, scenePage.height - 2 * Theme.space6 - settledHeight))
    }
    property real columnY: columnTop
    Behavior on columnY {
        enabled: !resizing.running
        NumberAnimation {
            duration: Theme.duration.slow * Theme.motionScale
            easing.type: Easing.BezierSpline; easing.bezierCurve: Theme.easing.standard
        }
    }
    Timer { id: resizing; interval: 100 }

    // A problem on the chooser (the keyring).
    readonly property var sceneBanner: shownView === "welcome" ? banner : null
    // The quiet links under the primary, by page and by how Google refused (`refusedBy`): never
    // a path that already failed.
    readonly property var shownLinks: {
        const password = { key: "password", label: qsTr("Use an app password") }
        const own = { key: "ownapp", label: qsTr("Use your own Google app") }
        const signIn = { key: "signin", label: qsTr("Use the Google sign-in") }
        switch (shownView) {
        case "gmail": return ownProject !== "" ? [password] : []
        case "gmailPassword": return googleSignIn ? [] : [own]
        case "browserError":
            if (browserIssuer !== "google") return []
            if (googleState === "refused") return [own]
            return ["denied", "partial", "timedOut", "noClient", "badClient"].includes(googleState) ? [password] : []
        case "gmailHelp":
            if (workspace) return refusedBy === "admin" ? [] : [own]
            return refusedBy === "none" ? [signIn] : refusedBy === "limit" ? [own] : []
        // It adds only the calendar to this account; Google's limit is no wall for a gmail.com
        // address with its own app, a Workspace admin's block is.
        case "gmailCalendar": return refusedBy === "limit" && !workspace && calendarSignIn !== "connected" ? [own] : []
        default: return []
        }
    }
    // The steps that hold a form in the slot, and those that show a problem banner there.
    readonly property bool formView: !["welcome", "waiting", "syncing", "done"].includes(shownView)
    readonly property bool bannerView: ["address", "found", "password", "manual", "limits", "proton", "trust", "gmailPassword", "importSignIn"].includes(shownView)
    // The provider's app-password page, as a link under the password field.
    readonly property string settingsText: !["password", "importSignIn"].includes(shownView) || helpPage("app_password") === "" ? ""
        : appPasswordHint !== "" ? qsTr("Open %1 settings").arg(providerName) : ""

    // A field that gets focus, or a banner that appears, scrolls into view in a short window.
    readonly property Item focusItem: Window.activeFocusItem
    onFocusItemChanged: Qt.callLater(ensureVisible, focusItem)
    onBannerChanged: Qt.callLater(() => ensureVisible(problemBanner))
    function ensureVisible(item) {
        if (!item || item === root || !item.visible || scenePage.contentHeight <= scenePage.height) return
        const top = item.mapToItem(scenePage.contentItem, 0, 0).y
        const bottom = top + item.height
        if (top < scenePage.contentY + 24)
            scenePage.contentY = Math.max(0, top - 24)
        else if (bottom > scenePage.contentY + scenePage.height - 24)
            scenePage.contentY = Math.min(scenePage.contentHeight - scenePage.height, bottom + 24 - scenePage.height)
    }

    // The client file Google Cloud gives. The portal has the focus while it is open: the page
    // changes when the window is active again.
    FileDialog {
        id: clientDialog
        title: qsTr("Choose the JSON file of your Google app")
        nameFilters: [qsTr("Google client file (*.json)")]
        onAccepted: root.readClientFile(String(selectedFile))
    }

    OnboardPage {
        id: scenePage
        anchors.fill: parent
        columnTop: root.columnY
        // The import's list is wider than the column (.ob-form--wide).
        columnWidth: root.shownView === "importChoose" ? 440 : 380
        step: stepColumn
        onStepSwapped: root.show()
        onHeightChanged: resizing.restart()
        Connections {
            target: scenePage.column
            function onImplicitHeightChanged() { root.keepRest() }
        }

        Loader {
            id: sceneLoader
            Layout.alignment: Qt.AlignHCenter
            Layout.preferredWidth: root.sceneSize
            Layout.preferredHeight: Math.round(root.sceneSize * 182 / 160)
            sourceComponent: OnboardScene {
                kind: "mail"
                size: root.sceneSize
                ground: root.islands ? Theme.island : Theme.canvas
                mode: root.sceneMode
            }
        }

        ColumnLayout {
            id: stepColumn
            Layout.fillWidth: true
            spacing: 0

            OnboardWords {
                id: sceneWords
                title: root.shownWords[0]
                body: root.shownWords[1]
                rising: root.hold === "done"
            }

            // The chooser (welcome) and the browser sign-in (waiting).
            Banner {
                visible: root.sceneBanner !== null
                Layout.fillWidth: true
                Layout.topMargin: 24
                tone: root.sceneBanner ? root.sceneBanner.tone : ""
                icon: root.sceneBanner ? root.sceneBanner.icon : "alert"
                text: root.sceneBanner ? root.sceneBanner.text : ""
            }
            // Accounts found in other mail apps (artboard MoveIn found): the card unfolds above
            // the buttons, 24 px under the words and 16 px over the buttons. With no card the
            // chooser is as before.
            Item {
                id: importCardBox
                visible: root.shownView === "welcome" && root.importReveal > 0
                Layout.alignment: Qt.AlignHCenter
                Layout.fillWidth: false
                Layout.preferredWidth: 320
                Layout.preferredHeight: 28 + Math.round(root.importReveal * (importCard.implicitHeight + 12))
                clip: root.importReveal < 1
                HelpCard {
                    id: importCard
                    anchors { left: parent.left; right: parent.right; bottom: parent.bottom; bottomMargin: 16 }
                    opacity: root.importReveal
                    icon: "download"
                    title: root.importAppNames.length === 1 ? qsTr("Found %1").arg(root.importAppNames[0])
                        : qsTr("Found %1 mail apps").arg(root.importAppNames.length)
                    subtitle: root.importAddresses.length === 1 ? qsTr("1 account you can add")
                        : qsTr("%1 accounts you can add").arg(root.importAddresses.length)
                    headAction: qsTr("Add them")
                    headIcon: ""
                    onHeadActionClicked: if (!root.working) root.chooseImports()
                }
            }
            ProviderButtons {
                id: chooser
                visible: root.shownView === "welcome"
                Layout.alignment: Qt.AlignHCenter
                Layout.topMargin: importCardBox.visible ? 0 : 28
                Layout.fillWidth: false
                Layout.preferredWidth: 300
                working: root.working
                googleSignIn: root.googleSignIn
                showCaldav: !root.firstRun
                onPicked: key => root.pick(key)
            }
            // Google's warning steps, as a reminder while the person is on Google's pages.
            HelpCard {
                id: waitSteps
                visible: root.shownView === "waiting" && root.browserIssuer === "google"
                Layout.alignment: Qt.AlignHCenter
                Layout.fillWidth: false
                Layout.preferredWidth: 320
                Layout.topMargin: 24
                steps: root.warnSteps
            }
            RowLayout {
                visible: root.shownView === "waiting" || (root.shownView === "welcome" && !root.firstRun)
                Layout.alignment: Qt.AlignHCenter
                Layout.topMargin: 24
                spacing: 8
                Button {
                    id: sceneCancel
                    size: "lg"
                    text: qsTr("Cancel")
                    enabled: root.busy !== "cancelling"
                    onClicked: root.back()
                }
            }
            // The browser sign-in waits: its page again, for a browser that was closed.
            Button {
                id: openAgainLink
                visible: root.shownView === "waiting"
                Layout.alignment: Qt.AlignHCenter
                Layout.topMargin: 4
                variant: "ghost"
                size: "sm"
                icon.name: "external"
                enabled: root.googleUrl !== ""
                text: qsTr("Open the browser again")
                onClicked: root.openUrl(root.googleUrl)
            }
            // No answer yet: Google may show "Access blocked". It grows in under the Cancel row,
            // so Cancel and its focus never move.
            Banner {
                id: blockedBanner
                visible: root.shownView === "waiting" && root.browserIssuer === "google"
                shown: root.googleBlocked
                Layout.alignment: Qt.AlignHCenter
                Layout.fillWidth: false
                Layout.preferredWidth: 320
                Layout.topMargin: 24
                stacked: true
                icon: "info"
                text: qsTr("If Google shows “Access blocked”, Google does not let Hyperbox sign in to this account.")
                action: qsTr("Use an app password")
                onActionClicked: root.useAppPassword()
            }

            // The slot (.ob-form): every other step, 320 px wide. In order: the checks,
            // the help card, facts, the server grid, the fields, then the actions.
            ColumnLayout {
                id: slot
                visible: root.formView
                Layout.alignment: Qt.AlignHCenter
                Layout.fillWidth: false
                // The import's list is wide (.ob-form--wide).
                Layout.preferredWidth: root.shownView === "importChoose" ? 440 : 320
                Layout.topMargin: 24
                spacing: 14

                // MoveIn choose: the accounts of each app, then what Hyperbox reads.
                ImportList {
                    id: importList
                    visible: root.shownView === "importChoose"
                    Layout.fillWidth: true
                    apps: root.mailApps ?? []
                    checked: root.importChecked
                    onToggled: key => root.toggleImport(key)
                }
                Label {
                    visible: root.shownView === "importChoose"
                    Layout.fillWidth: true
                    style: Theme.text.caption
                    color: Theme.fgMuted
                    wrapMode: Text.WordWrap
                    text: qsTr("Hyperbox reads only the account settings, never your passwords: you sign in again. Your mail comes from the server.")
                }
                // MoveIn summary: each account that came in, and each one skipped.
                SetupSteps {
                    id: importSummarySteps
                    visible: root.shownView === "importSummary"
                    Layout.fillWidth: true
                    steps: root.importSteps
                }

                // SetupAddress looking: the checks, after delay-spinner (T4).
                SetupSteps {
                    id: lookingSteps
                    visible: root.shownView === "looking"
                    Layout.fillWidth: true
                    steps: [
                        { state: "done", label: qsTr("Known providers"), meta: qsTr("no match") },
                        { state: "run", label: qsTr("Mail server records of %1…").arg(root.domain) },
                        { state: "wait", label: qsTr("Settings published by %1").arg(root.domain) }
                    ]
                }
                // Connecting and done: each check ends when its server answers (T7).
                SetupSteps {
                    id: connectSteps
                    visible: root.shownView === "checking"
                    Layout.fillWidth: true
                    steps: {
                        const checking = root.busy === "imap" || root.busy === "smtp"
                        const list = [
                            { state: root.busy === "imap" ? "run" : "done", label: qsTr("Mail"), meta: root.mailHostShown },
                            { state: root.busy === "imap" ? "wait" : root.busy === "smtp" ? "run" : "done", label: qsTr("Sending"), meta: root.sendHostShown }
                        ]
                        if (root.wantsCalendar) {
                            const count = root.calendar ? root.calendar.calendars.length : 0
                            list.push({
                                state: root.calendar ? "done" : checking ? "wait" : "run", label: qsTr("Calendar"),
                                meta: root.calendar ? (count === 1 ? qsTr("1 calendar") : qsTr("%1 calendars").arg(count))
                                    : root.busy === "calendar" ? root.calendarStart : ""
                            })
                        }
                        return list
                    }
                }
                // SetupProton looking and notRunning: Hyperbox looks for Bridge again
                // every few seconds.
                SetupSteps {
                    id: bridgeSteps
                    visible: root.shownView === "proton" && root.bridge !== "password"
                    Layout.fillWidth: true
                    steps: root.bridge === "notRunning"
                        ? [{ state: "warn", label: qsTr("Bridge is not running on this computer"),
                             detail: qsTr("Open Bridge, then click Try again. Hyperbox also checks again every few seconds.") }]
                        : [{ state: "run", label: qsTr("Looking for Bridge on this computer…") }]
                }
                // SetupCalendar checking: the typed calendar address.
                SetupSteps {
                    visible: root.shownView === "calendar" && root.calendarAddressCard && root.busy === "calendar"
                    Layout.fillWidth: true
                    steps: [{ state: "run", label: qsTr("Checking %1…").arg(root.checkingHost) }]
                }
                // ImapLimits: connected, with a limit to know about (F14).
                StatusCard {
                    id: statusCard
                    visible: root.shownView === "limits"
                    Layout.fillWidth: true
                    title: qsTr("Connected to %1").arg(root.domain)
                    detail: root.jmapHost !== "" ? root.jmapHost + " · JMAP" : root.imapHost + " · " + root.smtpHost
                }

                // The Gmail page: Google's warning, or the person's own Google app.
                HelpCard {
                    id: gmailCard
                    visible: root.shownView === "gmail"
                    Layout.fillWidth: true
                    icon: root.ownProject !== "" ? "check" : "info"
                    tone: root.ownProject !== "" ? "success" : ""
                    title: root.ownProject !== "" ? qsTr("Uses your own Google app") : qsTr("Google shows a warning first")
                    subtitle: root.ownProject !== "" ? root.ownProject : qsTr("Its review of Hyperbox is not finished.")
                    text: root.ownProject !== "" ? qsTr("Google shows its warning again for this account.") : ""
                    steps: root.ownProject !== "" ? root.warnSteps : []
                }

                // G2 and G4: how the browser sign-in ended, and the next step.
                Banner {
                    id: googleBannerItem
                    visible: root.shownView === "browserError"
                    Layout.fillWidth: true
                    tone: root.googleBanner ? root.googleBanner.tone : ""
                    icon: root.googleBanner ? root.googleBanner.icon : "info"
                    text: root.googleBanner ? root.googleBanner.text : ""
                }
                // A Workspace admin can trust Hyperbox by its client ID (public in every sign-in
                // link).
                CopyField {
                    id: clientIdField
                    visible: root.shownView === "browserError" && root.googleState === "refusedAdmin" && value !== ""
                    Layout.fillWidth: true
                    label: qsTr("Hyperbox client ID")
                    value: root.googleState === "refusedAdmin" ? root.googleError.details : ""
                    action: qsTr("Copy")
                    elide: Text.ElideMiddle
                    hint: qsTr("The admin can mark Hyperbox as Trusted with this ID in the Google Admin console, under Security › Access and data control › API controls.")
                }
                RowLayout {
                    visible: root.shownView === "browserError" && root.hasDetails && root.googleState !== "refusedAdmin"
                    Layout.topMargin: -6
                    spacing: 8
                    Button {
                        id: detailsButton
                        visible: root.hasDetails
                        variant: "ghost"
                        size: "sm"
                        text: root.showDetails ? qsTr("Hide details") : qsTr("Details")
                        onClicked: root.showDetails = !root.showDetails
                    }
                }
                Label {
                    visible: root.shownView === "browserError" && root.showDetails && root.hasDetails
                    Layout.fillWidth: true
                    style: Theme.text.caption
                    color: Theme.fgMuted
                    wrapMode: Text.WordWrap
                    text: root.googleError ? root.googleError.details : ""
                }

                // Google shows no App passwords page: 2-Step Verification, or the Workspace admin.
                HelpCard {
                    id: gmailHelpCard
                    visible: root.shownView === "gmailHelp"
                    Layout.fillWidth: true
                    icon: "alert"
                    tone: "warning"
                    title: root.workspace ? qsTr("Check with the admin") : qsTr("Check 2\u2011Step Verification")
                    subtitle: root.workspace ? qsTr("%1 uses Google Workspace").arg(root.domain) : ""
                    text: root.workspace
                        ? qsTr("Google shows the App passwords page only when 2\u2011Step Verification is on and the admin allows app passwords. Turn on 2\u2011Step Verification, or ask the admin to allow app passwords.")
                        : qsTr("Google shows the App passwords page only when 2\u2011Step Verification uses a code or a phone prompt. With security keys only, %1. With\u00a0Advanced Protection, Google lets only verified apps use Gmail, so Hyperbox cannot connect yet.")
                            .arg(root.refusedBy === "limit" ? qsTr("use your own Google app") : qsTr("use the Google sign-in"))
                }

                // Your own Google app: how to make it; after a good file, only the step a file
                // cannot prove. The card's height eases to its new content.
                Item {
                    id: ownAppCardBox
                    visible: root.shownView === "ownApp"
                    Layout.fillWidth: true
                    implicitHeight: ownAppCard.implicitHeight
                    clip: ownAppCardHeight.running
                    Behavior on implicitHeight {
                        enabled: root.settled
                        NumberAnimation {
                            id: ownAppCardHeight
                            duration: Theme.duration.base * Theme.motionScale
                            easing.type: Easing.BezierSpline
                            easing.bezierCurve: Theme.easing.standard
                        }
                    }
                    HelpCard {
                        id: ownAppCard
                        width: parent.width
                        readonly property bool collapsed: root.clientFile !== null && !root.ownSteps
                        title: qsTr("Make the app")
                        headAction: qsTr("Open Google Cloud")
                        steps: collapsed ? [] : root.ownAppSteps
                        // A file proves steps 1 to 3; a wrong file names the step it is about.
                        textFormat: Text.RichText
                        text: !collapsed ? "" : rich(root.clientFile.ok
                            ? [qsTr("Last step: in "), { strong: qsTr("Audience") }, qsTr(", select "), { strong: qsTr("Publish\u00a0app") }, qsTr(". In Testing, Google ends the sign-in every 7\u00a0days.")]
                            : [qsTr("Step 3: in "), { strong: qsTr("Clients") }, qsTr(", make a "), { strong: qsTr("Desktop\u00a0app") }, qsTr(" client and download its JSON file.")])
                        onHeadActionClicked: root.openUrl(root.googlePages.cloud)
                        StepsAction {
                            id: stepsToggle
                            visible: root.clientFile !== null
                            text: root.ownSteps ? qsTr("Hide steps") : qsTr("Show all steps")
                            icon.name: "chevron-down"
                            iconRotation: root.ownSteps ? 180 : 0
                            Accessible.description: root.ownSteps ? qsTr("expanded") : qsTr("collapsed")
                            onClicked: root.ownSteps = !root.ownSteps
                        }
                    }
                }
                // The client file: its name cut in the middle, and Change.
                TextField {
                    id: clientFileField
                    visible: root.shownView === "ownApp" && root.clientFile !== null
                    Layout.fillWidth: true
                    label: qsTr("Client file (JSON)")
                    icon: "file"
                    readOnly: true
                    error: root.clientFile === null || root.clientFile.ok ? ""
                        : root.clientFile.kind === "web" ? qsTr("This client is a Web application. In Google Cloud, make a client of the type Desktop\u00a0app.")
                        : root.clientFile.kind === "unreadable" ? qsTr("Hyperbox could not read this file. Choose it again.")
                        : qsTr("Hyperbox found no Google client in this file. Download the JSON file of a Desktop\u00a0app client.")
                    text: fileName.elidedText
                    trailing: Button {
                        id: changeFileButton
                        visible: root.clientFile !== null && root.clientFile.ok
                        variant: "ghost"
                        size: "sm"
                        text: qsTr("Change")
                        onClicked: root.chooseClientFile()
                    }
                    TextMetrics {
                        id: fileName
                        font: clientFileField.input.font
                        elide: Text.ElideMiddle
                        elideWidth: Math.max(0, clientFileField.input.width)
                        text: root.clientFile ? root.clientFile.file : ""
                    }
                }
                RowLayout {
                    id: clientFileOk
                    visible: root.shownView === "ownApp" && root.clientFile !== null && root.clientFile.ok
                    Layout.topMargin: -8
                    spacing: 6
                    Icon { name: "check"; size: 12; color: Theme.success }
                    Label {
                        Layout.fillWidth: true
                        style: Theme.text.caption
                        color: Theme.fgMuted
                        elide: Text.ElideRight
                        text: qsTr("Desktop app client · %1").arg(root.clientFile ? root.clientFile.project : "")
                    }
                }

                // After an app password connects: mail and sending, and the calendar that needs
                // the Google sign-in.
                SetupSteps {
                    id: calendarSteps
                    visible: root.shownView === "gmailCalendar"
                    Layout.fillWidth: true
                    steps: [
                        { state: "done", label: qsTr("Mail"), meta: root.mailHostShown },
                        { state: "done", label: qsTr("Sending"), meta: root.sendHostShown },
                        root.calendarSignIn === "connected" ? { state: "done", label: qsTr("Calendar"), meta: qsTr("Google Calendar") }
                        : root.calendarSignIn === "waiting" ? { state: "run", label: qsTr("Calendar") }
                        : root.calendarSignIn === "failed" ? { state: "warn", label: qsTr("Calendar"), detail: root.calendarSignInText }
                        : { state: "info", label: qsTr("Calendar"), detail: root.refusedBy === "none"
                            ? qsTr("An app\u00a0password gives no access to Google Calendar. The Google sign-in does. Google shows a warning first, because its review of Hyperbox is not finished.")
                            : root.googleSignIn ? qsTr("Google does not let Hyperbox sign in to the calendar now. Add the calendar later in the account settings.")
                            : qsTr("The calendar needs the Google sign-in. It opens when Google ends its review of Hyperbox.") }
                    ]
                }

                // Your own Google app in Testing: Google ends its sign-in after 7 days.
                HelpCard {
                    id: testingCard
                    visible: root.shownView === "ownAppTesting"
                    Layout.fillWidth: true
                    icon: "clock"
                    tone: "warning"
                    title: qsTr("Publish the app")
                    headAction: qsTr("Open Google Cloud")
                    steps: [[qsTr("In "), { strong: qsTr("Audience") }, qsTr(", select "), { strong: qsTr("Publish\u00a0app") }, "."],
                            [qsTr("Come back and select "), { strong: qsTr("Sign in again") }, qsTr(". Google does not end that sign-in after 7\u00a0days.")]]
                    onHeadActionClicked: root.openUrl(root.googlePages.audience)
                }

                // SetupAddress: what Hyperbox found, and what to do next (T5). The
                // password of an app-password provider needs no card: its field says how.
                HelpCard {
                    id: foundCard
                    visible: root.shownView === "found"
                        || (root.shownView === "password" && root.result !== "provider")
                    Layout.fillWidth: true
                    icon: root.shownFound ? root.shownFound.icon : ""
                    tone: root.shownFound ? root.shownFound.tone : ""
                    title: root.shownFound ? root.shownFound.subtitle : ""
                    text: root.shownFound ? root.shownFound.text : ""
                    facts: root.shownFound ? root.shownFound.facts : []
                }
                // SetupProton: how to set up Bridge.
                HelpCard {
                    id: bridgeHelp
                    visible: root.shownView === "proton"
                    Layout.fillWidth: true
                    title: qsTr("Set up Bridge first")
                    headAction: qsTr("Get Bridge")
                    steps: [qsTr("Install and open Proton Mail Bridge."),
                            qsTr("Sign in to Proton in Bridge."),
                            qsTr("Copy the password that Bridge shows for this address.")]
                    onHeadActionClicked: root.openUrl(root.helpPage("app_password"))
                }
                // SetupProton trust: the certificate, its fingerprint under Details.
                HelpCard {
                    id: bridgeCard
                    visible: root.shownView === "trust"
                    Layout.fillWidth: true
                    title: qsTr("Proton Mail Bridge")
                    facts: root.bridgeFacts
                    details: root.bridgeDetails
                }
                // SetupCalendar password: how to make the calendar's own password.
                HelpCard {
                    id: calendarHelp
                    visible: root.shownView === "calendar" && root.calendarKind === "password" && root.preset === "fastmail"
                    Layout.fillWidth: true
                    title: qsTr("Make a calendar password")
                    headAction: qsTr("Open Fastmail")
                    steps: [[qsTr("In Fastmail, open "), { path: qsTr("Settings › Privacy & Security › App passwords") }, "."],
                            [qsTr("Make a new app password with "), { strong: qsTr("Calendars") }, qsTr(" or "), { strong: qsTr("Mail, Contacts & Calendars") }, "."],
                            qsTr("Paste it below.")]
                    onHeadActionClicked: root.openUrl(root.helpPage("app_password"))
                }
                // SetupCalendar otherHost: what the person says yes to.
                Facts {
                    id: calendarFacts
                    visible: root.shownView === "calendar" && root.calendarKind === "other_host"
                    facts: [{ label: qsTr("You typed"), value: root.domain }, { label: qsTr("Calendars"), value: qsTr("%1 · TLS").arg(root.calendarHost) }]
                }
                // MoveIn signin: the servers from the other app.
                Facts {
                    id: importFactsItem
                    visible: root.shownView === "importSignIn" && root.importKind === "imap"
                    facts: root.importFacts
                }
                // Server settings of an imported account that needs a check: why.
                Banner {
                    id: importCheckBanner
                    visible: root.shownView === "manual" && root.importing && root.importCheck !== ""
                    Layout.fillWidth: true
                    tone: "warning"
                    icon: root.importCheck === "security" ? "lock" : "alert"
                    text: root.importCheck === "security"
                        ? qsTr("%1 connects to this account with no encryption. Hyperbox always encrypts: check the security with your provider.").arg(root.importApp)
                        : qsTr("%1 has no complete server settings for this account. Fill in the missing values.").arg(root.importApp)
                }

                // ImapCustom: each server with its port (92 px) and its security, then the
                // user name.
                GridLayout {
                    visible: root.shownView === "manual"
                    Layout.fillWidth: true
                    columns: 2
                    columnSpacing: 12
                    rowSpacing: 14
                    TextField {
                        id: imapHostField
                        Layout.fillWidth: true
                        Layout.alignment: Qt.AlignTop
                        label: qsTr("Incoming server (IMAP)")
                        readOnly: root.working || root.connected
                        error: root.problemKind === "not_found" && !root.sendingProblem
                            ? qsTr("Hyperbox cannot find %1. Check the server name.").arg(root.imapHost) : ""
                        text: root.imapHost
                        onTextChanged: root.imapHost = text
                    }
                    PortField {
                        id: imapPortField
                        readOnly: root.working || root.connected
                        port: root.imapPort
                        onEdited: value => root.imapPort = value
                    }
                    Segmented {
                        id: imapSecurityField
                        Layout.columnSpan: 2
                        Layout.topMargin: -6
                        label: qsTr("Incoming server security")
                        enabled: !root.working && !root.connected
                        options: [{ value: "tls", label: "TLS" }, { value: "starttls", label: "STARTTLS" }]
                        value: root.imapSecurity
                        onActivated: v => root.imapSecurity = v
                    }
                    TextField {
                        id: smtpHostField
                        Layout.fillWidth: true
                        Layout.alignment: Qt.AlignTop
                        label: qsTr("Outgoing server (SMTP)")
                        readOnly: root.working || root.connected
                        error: root.problemKind === "not_found" && root.sendingProblem
                            ? qsTr("Hyperbox cannot find %1. Check the server name.").arg(root.smtpHost) : ""
                        text: root.smtpHost
                        onTextChanged: root.smtpHost = text
                    }
                    PortField {
                        id: smtpPortField
                        readOnly: root.working || root.connected
                        port: root.smtpPort
                        onEdited: value => root.smtpPort = value
                    }
                    Segmented {
                        id: smtpSecurityField
                        Layout.columnSpan: 2
                        Layout.topMargin: -6
                        label: qsTr("Outgoing server security")
                        enabled: !root.working && !root.connected
                        options: [{ value: "tls", label: "TLS" }, { value: "starttls", label: "STARTTLS" }]
                        value: root.smtpSecurity
                        onActivated: v => root.smtpSecurity = v
                    }
                    TextField {
                        Layout.columnSpan: 2
                        Layout.fillWidth: true
                        label: qsTr("User name")
                        readOnly: root.working || root.connected
                        text: root.user
                        onTextChanged: root.user = text
                    }
                }

                // While the Google sign-in is off: why Gmail asks for an app password.
                Banner {
                    id: signInOffBanner
                    visible: root.shownView === "gmailPassword" && !root.googleSignIn
                    Layout.fillWidth: true
                    icon: "info"
                    text: qsTr("Until Google ends its review of Hyperbox, an app\u00a0password connects mail and sending. The\u00a0calendar comes later.")
                }

                // SetupAddress: the address. It stays editable: a change starts again (T5).
                TextField {
                    id: addressField
                    visible: root.shownView === "address" || root.shownView === "gmailPassword"
                    Layout.fillWidth: true
                    label: qsTr("Email address")
                    // The app password page: the icons and the placeholders say which is which.
                    hideLabel: root.shownView === "gmailPassword"
                    icon: "mail"
                    placeholderText: root.shownView === "gmailPassword" ? qsTr("Email address") : "name@example.com"
                    readOnly: root.working || root.connected
                    error: root.problemKind === "invalid" ? qsTr("Type a full email address, for example name@example.com.") : ""
                    text: root.address
                    onTextChanged: root.address = text
                }
                // The app password page: how to make one, before its field.
                HelpCard {
                    id: appPasswordCard
                    visible: root.shownView === "gmailPassword"
                    Layout.fillWidth: true
                    title: qsTr("Make an app password")
                    headAction: qsTr("Open Google")
                    steps: [[qsTr("Type "), { strong: "Hyperbox" }, qsTr(" as the app name.")],
                            [qsTr("Select "), { strong: qsTr("Create") }, qsTr(", then paste the 16\u00a0letters\u00a0below.")]]
                    onHeadActionClicked: root.openUrl(root.googlePages.appPasswords)
                    StepsAction {
                        id: noPasswordPageButton
                        text: qsTr("Google shows no App passwords page")
                        icon.name: "info"
                        onClicked: {
                            root.problem = null
                            root.step = "gmailHelp"
                        }
                    }
                }
                TextField {
                    id: passwordField
                    visible: root.shownView === "password" || root.shownView === "manual" || root.shownView === "gmailPassword"
                        || (root.shownView === "importSignIn" && root.importKind === "imap")
                    Layout.fillWidth: true
                    label: root.preset !== "" || root.shownView === "gmailPassword" ? qsTr("App password") : qsTr("Password")
                    hideLabel: root.shownView === "gmailPassword"
                    icon: "lock"
                    echoMode: TextInput.Password
                    placeholderText: root.shownView === "gmailPassword" ? qsTr("App password, 16\u00a0letters") : ""
                    readOnly: root.working || root.connected
                    hint: root.shownView === "importSignIn" ? root.appPasswordHint
                        : root.shownView !== "password" ? ""
                        : root.appPasswordHint !== "" ? root.appPasswordHint : root.help[""]
                    error: root.passwordError
                    text: root.password
                    onTextChanged: {
                        root.password = text
                        if (root.step === "gmailPassword" && root.problemKind === "password") root.problem = null
                    }
                    // A short app password says why once the person leaves the field or presses Enter.
                    Connections {
                        target: passwordField.input
                        function onEditingFinished() {
                            if (root.step === "gmailPassword" && root.password !== "") root.passwordTried = true
                        }
                    }
                }
                Button {
                    id: settingsLink
                    visible: root.settingsText !== ""
                    Layout.topMargin: -8
                    variant: "ghost"
                    size: "sm"
                    icon.name: "external"
                    text: root.settingsText
                    onClicked: root.openUrl(root.helpPage("app_password"))
                }
                Button {
                    id: importEditLink
                    readonly property bool ownEnter: true
                    visible: root.shownView === "importSignIn" && root.importKind === "imap"
                    Layout.topMargin: -8
                    variant: "ghost"
                    size: "sm"
                    icon.name: "pencil"
                    text: qsTr("Change server settings")
                    enabled: !root.working
                    onClicked: root.edit()
                }
                TextField {
                    id: bridgePasswordField
                    visible: root.shownView === "proton" && root.bridge === "password"
                    Layout.fillWidth: true
                    label: qsTr("Bridge password")
                    icon: "lock"
                    echoMode: TextInput.Password
                    readOnly: root.working
                    error: root.bridgePasswordError
                    text: root.password
                    onTextChanged: {
                        root.password = text
                        if (root.problemKind === "password") root.problem = null
                    }
                }
                // SetupCalendar notFound, checking, notCalendar: the calendar address.
                TextField {
                    id: calendarUrlField
                    visible: root.shownView === "calendar" && root.calendarAddressCard
                    Layout.fillWidth: true
                    label: qsTr("Calendar address")
                    icon: "calendar"
                    placeholderText: "https://dav.example.com/"
                    readOnly: root.working || root.connected
                    error: root.working ? ""
                        : root.calendarKind === "not_calendar" ? qsTr("%1 answered, but it has no calendars. Check the address with your provider.").arg(root.calendarHost)
                        : root.calendarKind === "invalid" ? qsTr("Enter the full address, starting with https://.")
                        : ""
                    text: root.calendarUrl
                    onTextChanged: root.calendarUrl = text
                }
                TextField {
                    id: calendarUserField
                    visible: root.shownView === "calendar" && root.calendarKind === "password" && root.preset === ""
                    Layout.fillWidth: true
                    label: qsTr("Calendar user name")
                    readOnly: root.working || root.connected
                    text: root.calendarUser
                    onTextChanged: root.calendarUser = text
                }
                TextField {
                    id: calendarPasswordField
                    visible: root.shownView === "calendar" && root.calendarKind === "password"
                    Layout.fillWidth: true
                    label: qsTr("Calendar app password")
                    icon: "lock"
                    echoMode: TextInput.Password
                    readOnly: root.working || root.connected
                    text: root.calendarPassword
                    onTextChanged: root.calendarPassword = text
                }

                // What went wrong with no field of its own (F8–F13), and the limit (F14).
                Banner {
                    id: problemBanner
                    visible: root.banner !== null && root.bannerView
                    Layout.fillWidth: true
                    tone: root.banner ? root.banner.tone : ""
                    icon: root.banner ? root.banner.icon : "alert"
                    text: root.banner ? root.banner.text : ""
                    action: root.banner ? root.banner.action : ""
                    onActionClicked: root.edit()
                }
                Banner {
                    visible: root.shownView === "limits"
                    Layout.fillWidth: true
                    icon: "archive"
                    text: root.checked && !root.checked.can_move
                        ? qsTr("This server cannot move mail safely. You can read and send mail; Archive and Move are off for this account.")
                        : qsTr("Hyperbox found no Archive folder. Archive is off until you choose a folder in Settings › Accounts.")
                }
                Banner {
                    visible: root.shownView === "calendar" && root.calendarKind === "offline" && !root.working
                    Layout.fillWidth: true
                    tone: "warning"
                    icon: "wifi-off"
                    text: qsTr("You are offline. Connect to the internet.")
                }

                // The primary action full width, the others under it as large ghosts.
                ColumnLayout {
                    Layout.fillWidth: true
                    Layout.topMargin: 4
                    spacing: 6
                    Button {
                        id: primaryButton
                        // A browser sign-in shows it only after an error; a bad client
                        // file has no new try.
                        visible: root.shownView !== "browserError" || root.googleError?.state !== "badClient"
                        Layout.fillWidth: true
                        variant: "primary"
                        size: "lg"
                        icon.name: root.primaryIcon
                        enabled: root.primaryEnabled
                        loading: root.primaryLoading
                        loadingLabel: root.primaryLoadingText
                        text: root.primaryText
                        onClicked: root.primary()
                    }
                    // The quiet ways out, right under the primary.
                    QuietLinks {
                        id: quietLinks
                        Layout.alignment: Qt.AlignHCenter
                        Layout.topMargin: -2
                        links: root.shownLinks
                        onPicked: key => key === "password" ? root.useAppPassword()
                            : key === "ownapp" ? root.useOwnApp() : root.openGmail(root.gmailFrom)
                    }
                    // The Gmail page: the two other paths.
                    ProviderList {
                        id: waysList
                        visible: root.shownView === "gmail" && root.ownProject === ""
                        Layout.fillWidth: true
                        Layout.topMargin: 4
                        label: qsTr("Other ways to connect")
                        providers: [
                            { key: "password", name: qsTr("App password"), description: qsTr("No calendar. Needs 2\u2011Step Verification.") },
                            { key: "ownapp", name: qsTr("Your own Google app"), description: qsTr("No limits. About 10 minutes in Google Cloud.") }
                        ]
                        onPicked: key => key === "password" ? root.useAppPassword() : root.useOwnApp()
                    }
                    // The pages after a save: the account is in, so no Back.
                    Button {
                        id: secondaryButton
                        visible: (root.shownView === "gmailCalendar" && root.refusedBy === "none" && root.calendarSignIn !== "connected")
                            || root.shownView === "ownAppTesting"
                        Layout.fillWidth: true
                        variant: "ghost"
                        size: "lg"
                        text: root.shownView === "ownAppTesting" ? qsTr("Continue for now") : qsTr("Not now")
                        onClicked: root.shownView === "ownAppTesting" ? root.finishOwnApp(root.addedName) : root.finishGmail()
                    }
                    Button {
                        id: editButton
                        visible: (root.shownView === "found" && root.result === "unverified")
                            || (root.shownView === "password" && (root.result === "unverified" || root.result === "settings"))
                        Layout.fillWidth: true
                        variant: "ghost"
                        size: "lg"
                        text: qsTr("Edit")
                        onClicked: root.edit()
                    }
                    Button {
                        id: anotherAccountButton
                        visible: root.shownView === "confirm"
                        Layout.fillWidth: true
                        variant: "ghost"
                        size: "lg"
                        text: qsTr("Use another account")
                        enabled: root.busy !== "saving"
                        onClicked: root.useAnotherAccount()
                    }
                    // The import: the next account, with no account saved for this one.
                    Button {
                        id: importSkipButton
                        visible: root.importing && root.importSkipViews.includes(root.shownView) && !root.ownForCalendar
                        Layout.fillWidth: true
                        variant: "ghost"
                        size: "lg"
                        text: qsTr("Skip this account")
                        readonly property bool ownEnter: true
                        enabled: !root.working && !root.connected
                        onClicked: root.skipImport("")
                    }
                    Button {
                        id: backButton
                        visible: !root.connected && !["confirm", "gmailCalendar", "ownAppTesting", "importSignIn", "importSummary"].includes(root.shownView)
                            && !(root.importing && (["proton", "trust"].includes(root.shownView) || (root.shownView === "manual" && root.importCheck !== "")
                                || (root.shownView === "gmailPassword" && !root.googleSignIn)))
                        Layout.fillWidth: true
                        variant: "ghost"
                        size: "lg"
                        text: root.shownView === "calendar" ? qsTr("Skip the calendar")
                            : (root.working && root.busy !== "keyring") || (root.inBrowser && !root.googleRefusal) ? qsTr("Cancel") : qsTr("Back")
                        enabled: root.busy !== "cancelling" && root.busy !== "saving"
                        onClicked: root.back()
                    }
                }
            }
        }
    }

    // The quiet links under a primary (artboard GmailConnect, .gc-after): 12 px muted text with
    // a middle dot between them, the ghost button's hover and press, a 24 px hit area.
    component QuietLinks: RowLayout {
        id: linkRow
        property var links: []
        signal picked(string key)
        // The link of `key`, for tests: they click the real one.
        function link(key) {
            for (let i = 0; i < linkRepeater.count; i++) {
                const item = linkRepeater.itemAt(i)
                if (item && item.button.key === key) return item.button
            }
            return null
        }
        visible: links.length > 0
        spacing: 0
        Repeater {
            id: linkRepeater
            model: linkRow.links
            delegate: RowLayout {
                id: linkCell
                required property var modelData
                required property int index
                readonly property alias button: linkButton
                spacing: 0
                Label {
                    visible: linkCell.index > 0
                    style: Theme.text.caption
                    color: Theme.fgSubtle
                    text: "·"
                }
                T.AbstractButton {
                    id: linkButton
                    readonly property string key: linkCell.modelData.key
                    // Enter runs the link, not the page's primary.
                    readonly property bool ownEnter: true
                    implicitWidth: Math.round(implicitContentWidth + leftPadding + rightPadding)
                    implicitHeight: 24
                    leftPadding: 6
                    rightPadding: 6
                    hoverEnabled: true
                    text: linkCell.modelData.label
                    Accessible.role: Accessible.Button
                    Accessible.name: text
                    onClicked: linkRow.picked(key)
                    contentItem: Label {
                        style: Theme.text.caption
                        color: linkButton.hovered || linkButton.down ? Theme.fg : Theme.fgMuted
                        verticalAlignment: Text.AlignVCenter
                        text: linkButton.text
                    }
                    background: Rectangle {
                        radius: Theme.radiusXs
                        color: linkButton.down ? Theme.surfacePressed : linkButton.hovered ? Theme.surfaceHover : Qt.alpha(Theme.surfaceHover, 0)
                        StateFade on color { instant: () => linkButton.hovered || linkButton.down }
                        FocusRing {
                            visible: linkButton.visualFocus
                            radius: Theme.radiusXs
                        }
                    }
                }
            }
        }
    }

    // A help card's footer action (kit HelpCard ghost action with an icon): 8 px under the
    // steps, its text on the step text's column. Enter runs it, not the page's primary.
    component StepsAction: Button {
        readonly property bool ownEnter: true
        Layout.topMargin: -4
        variant: "ghost"
        size: "sm"
        onCard: true
    }

    CaldavDialog {
        id: addAccountCaldavDialog
        onConnected: (id, name, calendars) => {
            root.handedOff = true
            root.added(name, calendars)
        }
    }

    // The chooser's three choices (artboard MailOnboard welcome): Google first and filled, then
    // Microsoft, then Other provider as a ghost.
    component ProviderButtons: ColumnLayout {
        property bool working: false
        property bool googleSignIn: true
        property bool showCaldav: false
        readonly property alias google: google
        readonly property alias microsoft: microsoft
        readonly property alias other: other
        signal picked(string key)
        spacing: 8
        Button {
            id: google
            Layout.fillWidth: true
            variant: "primary"
            size: "lg"
            icon.name: "google"
            text: parent.googleSignIn ? qsTr("Continue with Google") : qsTr("Continue with Gmail")
            tooltip: parent.googleSignIn ? "" : qsTr("Uses an app password until Google ends its review of Hyperbox")
            // Above: below, it would cover the next choice.
            tooltipAbove: true
            Accessible.description: tooltip
            enabled: !parent.working
            onClicked: parent.picked("google")
        }
        Button {
            id: microsoft
            Layout.fillWidth: true
            size: "lg"
            icon.name: "microsoft"
            text: qsTr("Continue with Microsoft")
            enabled: !parent.working
            onClicked: parent.picked("microsoft")
        }
        Button {
            id: other
            Layout.fillWidth: true
            variant: "ghost"
            size: "lg"
            icon.name: "mail"
            text: qsTr("Other provider")
            enabled: !parent.working
            onClicked: parent.picked("other")
        }
        Button {
            id: caldavChooserButton
            objectName: "caldavChooserButton"
            visible: parent.showCaldav
            Layout.fillWidth: true
            variant: "ghost"
            size: "lg"
            icon.name: "calendar"
            text: qsTr("CalDAV calendar")
            enabled: !parent.working
            onClicked: parent.picked("caldav")
        }
    }

    // Facts as a plain list (MailOnboard calendar, .hb-facts): the label muted, then the value.
    component Facts: GridLayout {
        id: list
        property var facts: []
        Layout.fillWidth: true
        columns: 2
        columnSpacing: 12
        rowSpacing: 4
        Repeater {
            model: list.facts.length * 2
            Label {
                required property int index
                readonly property var fact: list.facts[Math.floor(index / 2)]
                Layout.fillWidth: index % 2 === 1
                Layout.minimumWidth: 0
                style: Theme.text.caption
                color: index % 2 === 0 ? Theme.fgMuted : Theme.fg
                elide: Text.ElideRight
                text: index % 2 === 0 ? fact.label : fact.value
            }
        }
    }

    // The usage data notice of the first run (docs/adr/0026): a quiet line held at the bottom of
    // the window, under the column, with no choice; the switch is in Settings › General.
    RowLayout {
        objectName: "usageNotice"
        visible: root.firstRun && root.shownView === "welcome" && !Analytics.blocked
        anchors { bottom: parent.bottom; horizontalCenter: parent.horizontalCenter; bottomMargin: Theme.space6 }
        width: Math.min(implicitWidth, parent.width - 2 * Theme.space6)
        spacing: 6
        Label {
            Layout.fillWidth: true
            Layout.minimumWidth: 0
            style: Theme.text.caption
            color: Theme.fgSubtle
            wrapMode: Text.WordWrap
            text: qsTr("Hyperbox sends anonymous usage data, never your mail. You can turn it off in Settings.")
        }
        TextLink {
            objectName: "usageNoticeLink"
            Layout.alignment: Qt.AlignTop
            text: qsTr("What Hyperbox sends")
            onClicked: root.openUrl("https://hyperbox.email/privacy")
        }
    }

    // A port: digits only; once the person types one, the security no longer changes it.
    component PortField: TextField {
        property int port
        property bool typed: false
        signal edited(int value)
        Layout.preferredWidth: 92
        Layout.minimumWidth: 92
        Layout.maximumWidth: 92
        Layout.alignment: Qt.AlignTop
        label: qsTr("Port")
        text: String(port)
        input.validator: IntValidator { bottom: 1; top: 65535 }
        input.onTextEdited: {
            typed = true
            const value = parseInt(input.text)
            if (value > 0) edited(value)
        }
    }
}
