# Wraps the tree staged by packaging/push-gateway/build.sh (the static binary of a
# release archive); this is not a source RPM spec. build.sh defines gw_version,
# gw_release and gw_stage.

# The binary goes in as it was built and tested: no debuginfo subpackage, no strip, no
# other post-install processing.
%global debug_package %{nil}
%global _enable_debug_packages 0
%global _build_id_links none
%global __os_install_post %{nil}
%global __strip /bin/true

Name:           rustket-push-gateway
Version:        %{gw_version}
Release:        %{gw_release}
Summary:        Push gateway for Rocket.Chat servers (Rustket)
# The gateway itself; the statically linked crates, the Rust standard library and musl
# are listed with their licenses in /usr/share/doc/rustket-push-gateway/THIRD-PARTY-NOTICES.txt.
License:        MIT
URL:            https://github.com/sokolcloud/rustket

# A static binary: no library dependencies (the generator would still ask for the
# dynamic loader's GNU_HASH support). It verifies Google, Apple and Rocket.Chat's gateway with
# the system's CA certificates.
AutoReq:        no
Requires:       ca-certificates
Requires(pre):  /usr/sbin/groupadd
Requires(pre):  /usr/sbin/useradd

%description
A small relay that a Rocket.Chat server uses as its push gateway. Pushes for
Rustket go out through Firebase (Android) and Apple (iPhone); everything else
(the official apps) is forwarded unchanged to Rocket.Chat's own gateway, so
both kinds of apps get their notifications from one server.

The service rustket-push-gateway starts once the administrator has written
/etc/rustket-push-gateway/config.toml; an example is in
/usr/share/doc/rustket-push-gateway.

%prep

%build

%install
cp -a "%{gw_stage}/." "%{buildroot}/"

%pre
# The service's user, before the files: the configuration directory belongs to its group.
getent group rustket-push-gateway >/dev/null || groupadd -r rustket-push-gateway
getent passwd rustket-push-gateway >/dev/null ||
    useradd -r -g rustket-push-gateway -d / -s /sbin/nologin \
        -c "Rustket push gateway" rustket-push-gateway
exit 0

%post
# A new installation starts nothing: there is no configuration yet.
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload >/dev/null 2>&1 || :
fi

%preun
if [ "$1" -eq 0 ] && [ -d /run/systemd/system ]; then
    systemctl disable --now rustket-push-gateway.service >/dev/null 2>&1 || :
fi

%postun
# An upgrade restarts a running gateway.
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload >/dev/null 2>&1 || :
    if [ "$1" -ge 1 ]; then
        systemctl try-restart rustket-push-gateway.service >/dev/null 2>&1 || :
    fi
fi

%files
/usr/bin/rustket-push-gateway
/usr/lib/systemd/system/rustket-push-gateway.service
# The administrator's configuration and secrets, readable by the service's group only.
%dir %attr(0750,root,rustket-push-gateway) /etc/rustket-push-gateway
%dir /usr/share/doc/rustket-push-gateway
%doc /usr/share/doc/rustket-push-gateway/config.example.toml
%doc /usr/share/doc/rustket-push-gateway/THIRD-PARTY-NOTICES.txt
%dir /usr/share/licenses/rustket-push-gateway
%license /usr/share/licenses/rustket-push-gateway/LICENSE
