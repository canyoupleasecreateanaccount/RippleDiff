import importlib


def target():
    return 1


def by_getattr(obj, name):
    return getattr(obj, name)()


def by_import(mod):
    return importlib.import_module(mod).run()


def callback(fn):
    return fn()


def pass_callback():
    return callback(target)
