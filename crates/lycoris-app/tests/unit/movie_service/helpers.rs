impl ExternalMpeg2Backend {
    fn helper(executable: PathBuf, arguments: Vec<OsString>) -> Self {
        Self {
            locator: BackendLocator::Explicit(executable),
            arguments: BackendArguments::Helper(arguments),
        }
    }
}
