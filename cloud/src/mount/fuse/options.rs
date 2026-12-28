pub fn mount_config(name: &str) -> fuser::Config {
    let mut cfg = fuser::Config::default();
    cfg.mount_options = vec![
        fuser::MountOption::FSName(name.into()),
        fuser::MountOption::DefaultPermissions,
        fuser::MountOption::NoAtime,
        fuser::MountOption::AutoUnmount,
        fuser::MountOption::Exec,
    ];
    cfg.acl = fuser::SessionACL::RootAndOwner;
    cfg.n_threads = Some(4);
    cfg.clone_fd = true;
    cfg
}
