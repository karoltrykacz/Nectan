use fuser::BackgroundSession;
use tracing::debug;

pub async fn run_notifier(session: BackgroundSession) {
    let notifier = session.notifier();

    // notifier.inval_inode(ino, offset, len)

    // notifier.inc_epoch()

    // notifier.store(ino, offset, data)

    // notifier.delete(parent, child, name)

    // notifier.expire_entry(parent, name)

    // notifier.poll(kh)

    // notifier.inval_entry(parent, name)

    // for event in events {
    //     let result = match event {
    //         Event::Changed { ino } => notifier.inval_inode(ino, 0, 0),
    //         Event::Entry { parent, name } => {
    //             let _ =
    //                 notifier.inval_entry(parent, OsStr::new(&name));
    //             notifier.inval_inode(parent, 0, 0)
    //         }
    //     };
    //     if let Err(e) = result {
    //         debug!("invalidate failed: {e}");
    //     }
    // }
}
