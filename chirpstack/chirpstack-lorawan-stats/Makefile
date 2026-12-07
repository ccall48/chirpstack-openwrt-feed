include $(TOPDIR)/rules.mk

PKG_NAME:=chirpstack-lorawan-stats
PKG_VERSION:=0.2.0
PKG_RELEASE:=1

PKG_LICENSE:=MIT

PKG_BUILD_DEPENDS:=rust/host

include $(INCLUDE_DIR)/package.mk
include $(TOPDIR)/feeds/packages/lang/rust/rust-package.mk

# Required to build the vendored libzmq (zeromq-src).
export CXX:=$(TARGET_CXX_NOCACHE)

define Package/chirpstack-lorawan-stats
	SECTION:=chirpstack
	CATEGORY:=ChirpStack
	TITLE:=ChirpStack LoRaWAN statistics
	DEPENDS:=+libstdcpp +chirpstack-concentratord +luci-app-statistics +collectd-mod-exec
endef

define Package/chirpstack-lorawan-stats/description
	Collects LoRaWAN statistics (active / busy devices, uplink / downlink
	airtime and packets per data-rate, channel usage, SNR / RSSI) from all
	ChirpStack Concentratord instances. Adds a LoRaWAN dashboard under
	ChirpStack -> LoRaWAN Statistics and graphs to LuCI Statistics.
endef

define Package/chirpstack-lorawan-stats/install
	$(INSTALL_DIR) $(1)/usr/bin
	$(INSTALL_BIN) $(PKG_INSTALL_DIR)/bin/chirpstack-lorawan-stats $(1)/usr/bin/

	$(INSTALL_DIR) $(1)/etc/init.d
	$(INSTALL_BIN) ./files/chirpstack-lorawan-stats.init $(1)/etc/init.d/chirpstack-lorawan-stats

	$(INSTALL_DIR) $(1)/etc/uci-defaults
	$(INSTALL_BIN) ./files/90-configure-chirpstack-lorawan-stats $(1)/etc/uci-defaults

	$(INSTALL_DIR) $(1)/www/luci-static/resources/statistics/rrdtool/definitions
	$(INSTALL_DATA) ./files/luci/lorawan-collectd.js $(1)/www/luci-static/resources/statistics/rrdtool/definitions/lorawan.js

	$(INSTALL_DIR) $(1)/www/luci-static/resources/view/chirpstack
	$(INSTALL_DATA) ./files/luci/view/lorawan-stats.js $(1)/www/luci-static/resources/view/chirpstack/lorawan-stats.js

	$(INSTALL_DIR) $(1)/usr/libexec/rpcd
	$(INSTALL_BIN) ./files/luci/lorawan-stats.rpcd $(1)/usr/libexec/rpcd/lorawan-stats

	$(INSTALL_DIR) $(1)/usr/share/rpcd/acl.d
	$(INSTALL_DATA) ./files/luci/acl.json $(1)/usr/share/rpcd/acl.d/luci-app-chirpstack-lorawan-stats.json

	$(INSTALL_DIR) $(1)/usr/share/luci/menu.d
	$(INSTALL_DATA) ./files/luci/menu.json $(1)/usr/share/luci/menu.d/luci-app-chirpstack-lorawan-stats.json
endef

# rpcd only discovers exec plugins at startup.
define Package/chirpstack-lorawan-stats/postinst
#!/bin/sh
[ -n "$${IPKG_INSTROOT}" ] || /etc/init.d/rpcd restart
exit 0
endef

$(eval $(call RustBinPackage,chirpstack-lorawan-stats))
$(eval $(call BuildPackage,chirpstack-lorawan-stats))
