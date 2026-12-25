#include "WePlasmaPlugin.hpp"
#include "WePlasmaSurfaceItem.hpp"

#include <qqml.h>

void WePlasmaPlugin::registerTypes(const char* uri) {
    qmlRegisterType<WePlasmaSurfaceItem>(uri, 1, 0, "WePlasmaSurface");
}
