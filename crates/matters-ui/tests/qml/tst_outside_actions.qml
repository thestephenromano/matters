import QtQuick
import QtTest
import matters

// Outside actions in the open window (#204): an agent's change, made over
// the automation interface as a real call (`FakeAgent`), shows at once
// with a notice naming the agent; Undo takes the whole action back, lists
// what it left, and the agent's history in Preferences can undo it later.
// An open editor keeps what is typed in it. The clients are kept in the
// database the test files share, so each test removes the ones it made.
Item {
    width: 960
    height: 680

    MainView {
        id: view
        anchors.fill: parent
    }

    FakeAgent {
        id: agent
    }

    TestCase {
        id: testCase
        name: "OutsideActions"
        when: windowShown

        readonly property var controller: view.appController
        readonly property var list: view.taskList

        function child(name) {
            return findChild(view, name);
        }

        function clients() {
            return JSON.parse(controller.automationClientsJson());
        }

        // Allow a client called `name` with every permission an agent
        // needs here; its token.
        function allow(name) {
            const token = controller.allowAutomationClient(name);
            verify(token !== "", "allowed");
            const id = clients().find(c => c.name === name).id;
            for (const p of ["Create", "Organise", "Trash"])
                verify(controller.setAutomationPermission(id, p, true));
            return token;
        }

        function clientId(name) {
            return clients().find(c => c.name === name).id;
        }

        // Make `changes` as client `token` would, over D-Bus; the IDs made.
        function apply(token, changes) {
            const made = JSON.parse(agent.apply(token, JSON.stringify(changes)));
            compare(made.error, "", "the agent's batch is applied");
            return made.ids;
        }

        function settle() {
            tryVerify(() => {
                for (let i = 0; i < list.count; ++i) {
                    const item = list.itemAtIndex(i);
                    if (item && item.height !== item.targetHeight)
                        return false;
                }
                return true;
            }, 2000, "rows finish animating");
            wait(view.reduceMotion ? 30 : 260);
        }

        function indexOf(title) {
            for (let i = 0; i < list.count; ++i) {
                if (list.model.titleAt(i) === title)
                    return i;
            }
            return -1;
        }

        function rowFor(title) {
            for (let i = 0; i < list.count; ++i) {
                const item = list.itemAtIndex(i);
                if (item && item.title === title)
                    return item;
            }
            return null;
        }

        // Listed, at once: no restart, no reload by hand.
        function listed(title, what) {
            tryVerify(() => indexOf(title) >= 0, 2000, what || ("'" + title + "' is listed"));
        }

        function unlisted(title, what) {
            tryVerify(() => indexOf(title) < 0, 2000, what || ("'" + title + "' is not listed"));
        }

        function waitForRow(title) {
            listed(title);
            list.positionViewAtIndex(indexOf(title), ListView.Contain);
            tryVerify(() => rowFor(title) !== null, 2000, "'" + title + "' is shown");
            settle();
            return rowFor(title);
        }

        function noticeText() {
            return child("undoText").text;
        }

        function init() {
            view.hideUndo();
            controller.selectView("inbox");
            list.expandedTaskId = "";
            settle();
        }

        function cleanup() {
            for (const name of ["outsideLeftDialog", "automationHistoryDialog", "automationDialog", "preferencesDialog"]) {
                const p = child(name);
                if (p.visible)
                    p.close();
                tryVerify(() => !p.visible, 2000, name + " has closed");
            }
            view.hideUndo();
            list.expandedTaskId = "";
            for (const c of clients()) {
                if (c.builtIn)
                    continue;
                if (c.allowed)
                    controller.revokeAutomationClient(c.id);
                controller.removeAutomationClient(c.id);
            }
            compare(clients().filter(c => !c.builtIn).length, 0, "the test's clients are gone");
        }

        function test_each_kind_of_outside_change_shows_at_once() {
            const token = allow("Planner");
            const inbox = controller.inboxCount;
            const [task] = apply(token, [{ op: "create_task", title: "oa-made" }]);
            listed("oa-made", "a task the agent made is listed at once");
            compare(controller.inboxCount, inbox + 1, "and counted in the sidebar");
            const toast = child("undoToast");
            verify(toast.visible, "a notice says so");
            compare(noticeText(), "Planner changed 1 item", "naming the agent");

            apply(token, [{ op: "update", id: task, title: "oa-renamed" }]);
            listed("oa-renamed", "renamed in place");
            unlisted("oa-made");

            apply(token, [{ op: "update", id: task, when: "today" }]);
            unlisted("oa-renamed", "scheduled for today, it leaves the Inbox");
            controller.selectView("today");
            listed("oa-renamed", "and is in Today");

            const [project] = apply(token, [
                { op: "create_project", title: "oa-project" },
            ]);
            apply(token, [{ op: "move", id: task, to: "project:" + project }]);
            controller.selectProject(project);
            listed("oa-renamed", "moved into the agent's project");

            apply(token, [{ op: "complete", id: task }]);
            tryVerify(() => indexOf("oa-renamed") < 0 || waitForRow("oa-renamed").done, 2000,
                      "completed");
            controller.selectView("logbook");
            listed("oa-renamed", "and in the Logbook");

            apply(token, [
                { op: "trash", id: task },
                { op: "update", id: project, title: "oa-project renamed" },
            ]);
            unlisted("oa-renamed", "trashed, it leaves the Logbook");
            controller.selectView("trash");
            listed("oa-renamed", "and is in the Trash");
            compare(noticeText(), "Planner changed 2 items");

            // Undo takes the whole last action back.
            mouseClick(child("undoButton"));
            unlisted("oa-renamed", "put back out of the Trash");
            verify(!toast.visible, "the notice goes");
            controller.selectView("logbook");
            listed("oa-renamed", "back where it was");
            verify(JSON.parse(controller.projectsJson).some(p => p.title === "oa-project"),
                   "and the project has its name again");
            compare(controller.errorMessage, "");
            controller.trashProject(project);
            controller.emptyTrash();
        }

        function test_an_open_editor_keeps_what_is_typed_when_an_agent_changes_its_task() {
            const token = allow("Editor");
            const [task, other] = apply(token, [
                { op: "create_task", title: "oa-editing" },
                { op: "create_task", title: "oa-other" },
            ]);
            const row = waitForRow("oa-editing");
            list.expandedTaskId = row.taskId;
            tryVerify(() => row.isExpanded && row.height === row.targetHeight, 2000, "open");
            settle();
            const input = findChild(row, "titleInput");
            mouseClick(input);
            verify(input.activeFocus);
            keyClick(Qt.Key_A, Qt.ControlModifier);
            for (const c of "half typed")
                keyClick(c);

            apply(token, [
                { op: "update", id: task, notes: "From the agent" },
                { op: "update", id: other, title: "oa-other renamed" },
            ]);
            listed("oa-other renamed", "the outside change has arrived");
            settle();
            compare(rowFor("oa-editing") || row, row, "the row being edited is the same row");
            compare(input.text, "half typed", "the unsaved title is kept");
            verify(input.activeFocus, "and the cursor stays in it");
            verify(row.isExpanded, "the task stays open");
            tryCompare(findChild(row, "notesInput"), "text", "From the agent");

            keyClick(Qt.Key_Return);
            tryVerify(() => indexOf("half typed") >= 0, 2000, "what was typed is saved");
            controller.trashTask(task);
            controller.trashTask(other);
            controller.emptyTrash();
        }

        function test_a_task_open_in_the_window_can_be_trashed_by_an_agent() {
            const token = allow("Tidier");
            const [task] = apply(token, [{ op: "create_task", title: "oa-open" }]);
            const row = waitForRow("oa-open");
            list.selectedTaskId = row.taskId;
            list.expandedTaskId = row.taskId;
            settle();
            apply(token, [{ op: "trash", id: task }]);
            unlisted("oa-open", "gone from the list at once");
            compare(controller.errorMessage, "", "without an error");
            // Undo brings it back, as the window's own Trash notice would.
            mouseClick(child("undoButton"));
            listed("oa-open", "back after Undo");
            controller.trashTask(task);
            controller.emptyTrash();
        }

        function test_undo_leaves_and_lists_what_changed_since() {
            const token = allow("Sorter");
            const [one, two] = apply(token, [
                { op: "create_task", title: "oa-one" },
                { op: "create_task", title: "oa-two" },
            ]);
            apply(token, [
                { op: "update", id: one, title: "oa-one by agent" },
                { op: "update", id: two, title: "oa-two by agent" },
            ]);
            listed("oa-two by agent");
            // In the window, before Undo: the user renames Two again.
            verify(controller.renameTask(two, "oa-two by me"));
            verify(child("undoToast").visible, "the agent's notice is still up");
            mouseClick(child("undoButton"));
            listed("oa-one", "One goes back");
            listed("oa-two by me", "Two is left as the user made it");
            const left = child("outsideLeftDialog");
            tryVerify(() => left.opened, 2000, "and the user is told");
            compare(left.items.length, 1, "only Two is left");
            compare(findChild(left.contentItem, "outsideLeftItem").text,
                    "Task “oa-two by agent”: changed since");
            left.close();
            controller.trashTask(one);
            controller.trashTask(two);
            controller.emptyTrash();
        }

        function test_an_agents_history_in_preferences_undoes_an_older_action() {
            const token = allow("Historian");
            const [task] = apply(token, [{ op: "create_task", title: "oa-history" }]);
            apply(token, [{ op: "update", id: task, title: "oa-history renamed" }]);
            view.hideUndo();

            const prefs = child("preferencesDialog");
            prefs.open();
            tryVerify(() => prefs.opened, 2000);
            mouseClick(findChild(prefs, "automationButton"));
            const page = child("automationDialog");
            tryVerify(() => page.opened, 2000);
            const id = clientId("Historian");
            mouseClick(findChild(page.contentItem, "automationHistory-" + id));
            const history = child("automationHistoryDialog");
            tryVerify(() => history.opened, 2000, "the agent's history opens");
            // Laid out, as a user sees it, before anything is clicked.
            settle();
            verify(!page.visible, "in place of the page");
            compare(history.actions.length, 2, "both actions, newest first");
            compare(history.actions[0].items[0].title, "oa-history renamed");

            // The older action: the task it made goes to the Trash. The
            // rename after it changed the task since, so the task is left.
            const older = history.actions[1].id;
            const undo = findChild(history.contentItem, "automationHistoryUndo-" + older);
            verify(undo.enabled);
            mouseClick(undo);
            const left = child("outsideLeftDialog");
            tryVerify(() => left.opened, 2000, "the renamed task is left");
            left.close();
            tryVerify(() => !left.visible, 2000);
            tryVerify(() => history.actions[1].undone, 2000, "marked undone");
            const again = findChild(history.contentItem, "automationHistoryUndo-" + older);
            verify(!again.enabled, "and can't be undone twice");
            compare(again.text, "Undone");

            // The newer one, then the older's task can go.
            mouseClick(findChild(history.contentItem, "automationHistoryUndo-" + history.actions[0].id));
            listed("oa-history", "the rename is undone");
            history.close();
            tryVerify(() => page.opened, 2000, "back to the page");
            page.close();
            controller.trashTask(task);
            controller.emptyTrash();
        }
    }
}
