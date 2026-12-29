//! Generated from CPython 3.13: the exception classes of the standard library.

/// Exception classes of the standard library by the names modules give them,
/// each with its method resolution order (the class itself first, without
/// `object`), sorted by name.
pub const STDLIB_EXCEPTIONS: &[(&str, &str)] = &[
    (
        "argparse.ArgumentError",
        "argparse.ArgumentError Exception BaseException",
    ),
    (
        "argparse.ArgumentTypeError",
        "argparse.ArgumentTypeError Exception BaseException",
    ),
    (
        "asyncio.BrokenBarrierError",
        "asyncio.exceptions.BrokenBarrierError RuntimeError Exception BaseException",
    ),
    (
        "asyncio.CancelledError",
        "asyncio.exceptions.CancelledError BaseException",
    ),
    (
        "asyncio.IncompleteReadError",
        "asyncio.exceptions.IncompleteReadError EOFError Exception BaseException",
    ),
    (
        "asyncio.InvalidStateError",
        "asyncio.exceptions.InvalidStateError Exception BaseException",
    ),
    (
        "asyncio.LimitOverrunError",
        "asyncio.exceptions.LimitOverrunError Exception BaseException",
    ),
    (
        "asyncio.QueueEmpty",
        "asyncio.queues.QueueEmpty Exception BaseException",
    ),
    (
        "asyncio.QueueFull",
        "asyncio.queues.QueueFull Exception BaseException",
    ),
    (
        "asyncio.QueueShutDown",
        "asyncio.queues.QueueShutDown Exception BaseException",
    ),
    (
        "asyncio.SendfileNotAvailableError",
        "asyncio.exceptions.SendfileNotAvailableError RuntimeError Exception BaseException",
    ),
    (
        "asyncio.TimeoutError",
        "TimeoutError OSError Exception BaseException",
    ),
    (
        "asyncio.exceptions.BrokenBarrierError",
        "asyncio.exceptions.BrokenBarrierError RuntimeError Exception BaseException",
    ),
    (
        "asyncio.exceptions.CancelledError",
        "asyncio.exceptions.CancelledError BaseException",
    ),
    (
        "asyncio.exceptions.IncompleteReadError",
        "asyncio.exceptions.IncompleteReadError EOFError Exception BaseException",
    ),
    (
        "asyncio.exceptions.InvalidStateError",
        "asyncio.exceptions.InvalidStateError Exception BaseException",
    ),
    (
        "asyncio.exceptions.LimitOverrunError",
        "asyncio.exceptions.LimitOverrunError Exception BaseException",
    ),
    (
        "asyncio.exceptions.SendfileNotAvailableError",
        "asyncio.exceptions.SendfileNotAvailableError RuntimeError Exception BaseException",
    ),
    (
        "asyncio.exceptions.TimeoutError",
        "TimeoutError OSError Exception BaseException",
    ),
    (
        "asyncio.queues.QueueEmpty",
        "asyncio.queues.QueueEmpty Exception BaseException",
    ),
    (
        "asyncio.queues.QueueFull",
        "asyncio.queues.QueueFull Exception BaseException",
    ),
    (
        "asyncio.queues.QueueShutDown",
        "asyncio.queues.QueueShutDown Exception BaseException",
    ),
    ("bdb.BdbQuit", "bdb.BdbQuit Exception BaseException"),
    (
        "binascii.Error",
        "binascii.Error ValueError Exception BaseException",
    ),
    (
        "binascii.Incomplete",
        "binascii.Incomplete Exception BaseException",
    ),
    (
        "calendar.IllegalMonthError",
        "calendar.IllegalMonthError ValueError IndexError LookupError Exception BaseException",
    ),
    (
        "calendar.IllegalWeekdayError",
        "calendar.IllegalWeekdayError ValueError Exception BaseException",
    ),
    ("calendar.error", "ValueError Exception BaseException"),
    (
        "concurrent.futures.BrokenExecutor",
        "concurrent.futures._base.BrokenExecutor RuntimeError Exception BaseException",
    ),
    (
        "concurrent.futures.CancelledError",
        "concurrent.futures._base.CancelledError concurrent.futures._base.Error Exception BaseException",
    ),
    (
        "concurrent.futures.InvalidStateError",
        "concurrent.futures._base.InvalidStateError concurrent.futures._base.Error Exception BaseException",
    ),
    (
        "concurrent.futures.TimeoutError",
        "TimeoutError OSError Exception BaseException",
    ),
    (
        "concurrent.futures.process.BrokenProcessPool",
        "concurrent.futures.process.BrokenProcessPool concurrent.futures._base.BrokenExecutor RuntimeError Exception BaseException",
    ),
    (
        "concurrent.futures.thread.BrokenThreadPool",
        "concurrent.futures.thread.BrokenThreadPool concurrent.futures._base.BrokenExecutor RuntimeError Exception BaseException",
    ),
    (
        "configparser.DuplicateOptionError",
        "configparser.DuplicateOptionError configparser.Error Exception BaseException",
    ),
    (
        "configparser.DuplicateSectionError",
        "configparser.DuplicateSectionError configparser.Error Exception BaseException",
    ),
    (
        "configparser.Error",
        "configparser.Error Exception BaseException",
    ),
    (
        "configparser.InterpolationDepthError",
        "configparser.InterpolationDepthError configparser.InterpolationError configparser.Error Exception BaseException",
    ),
    (
        "configparser.InterpolationError",
        "configparser.InterpolationError configparser.Error Exception BaseException",
    ),
    (
        "configparser.InterpolationMissingOptionError",
        "configparser.InterpolationMissingOptionError configparser.InterpolationError configparser.Error Exception BaseException",
    ),
    (
        "configparser.InterpolationSyntaxError",
        "configparser.InterpolationSyntaxError configparser.InterpolationError configparser.Error Exception BaseException",
    ),
    (
        "configparser.MissingSectionHeaderError",
        "configparser.MissingSectionHeaderError configparser.ParsingError configparser.Error Exception BaseException",
    ),
    (
        "configparser.MultilineContinuationError",
        "configparser.MultilineContinuationError configparser.ParsingError configparser.Error Exception BaseException",
    ),
    (
        "configparser.NoOptionError",
        "configparser.NoOptionError configparser.Error Exception BaseException",
    ),
    (
        "configparser.NoSectionError",
        "configparser.NoSectionError configparser.Error Exception BaseException",
    ),
    (
        "configparser.ParsingError",
        "configparser.ParsingError configparser.Error Exception BaseException",
    ),
    ("copy.Error", "copy.Error Exception BaseException"),
    ("copy.error", "copy.Error Exception BaseException"),
    ("csv.Error", "_csv.Error Exception BaseException"),
    (
        "ctypes.ArgumentError",
        "ctypes.ArgumentError Exception BaseException",
    ),
    ("curses.error", "_curses.error Exception BaseException"),
    (
        "curses.panel.error",
        "_curses_panel.error Exception BaseException",
    ),
    (
        "dataclasses.FrozenInstanceError",
        "dataclasses.FrozenInstanceError AttributeError Exception BaseException",
    ),
    ("dbm.dumb.error", "OSError Exception BaseException"),
    (
        "dbm.sqlite3.error",
        "dbm.sqlite3.error OSError Exception BaseException",
    ),
    (
        "decimal.Clamped",
        "decimal.Clamped decimal.DecimalException ArithmeticError Exception BaseException",
    ),
    (
        "decimal.ConversionSyntax",
        "decimal.ConversionSyntax decimal.InvalidOperation decimal.DecimalException ArithmeticError Exception BaseException",
    ),
    (
        "decimal.DecimalException",
        "decimal.DecimalException ArithmeticError Exception BaseException",
    ),
    (
        "decimal.DivisionByZero",
        "decimal.DivisionByZero decimal.DecimalException ZeroDivisionError ArithmeticError Exception BaseException",
    ),
    (
        "decimal.DivisionImpossible",
        "decimal.DivisionImpossible decimal.InvalidOperation decimal.DecimalException ArithmeticError Exception BaseException",
    ),
    (
        "decimal.DivisionUndefined",
        "decimal.DivisionUndefined decimal.InvalidOperation decimal.DecimalException ZeroDivisionError ArithmeticError Exception BaseException",
    ),
    (
        "decimal.FloatOperation",
        "decimal.FloatOperation decimal.DecimalException ArithmeticError TypeError Exception BaseException",
    ),
    (
        "decimal.Inexact",
        "decimal.Inexact decimal.DecimalException ArithmeticError Exception BaseException",
    ),
    (
        "decimal.InvalidContext",
        "decimal.InvalidContext decimal.InvalidOperation decimal.DecimalException ArithmeticError Exception BaseException",
    ),
    (
        "decimal.InvalidOperation",
        "decimal.InvalidOperation decimal.DecimalException ArithmeticError Exception BaseException",
    ),
    (
        "decimal.Overflow",
        "decimal.Overflow decimal.Inexact decimal.Rounded decimal.DecimalException ArithmeticError Exception BaseException",
    ),
    (
        "decimal.Rounded",
        "decimal.Rounded decimal.DecimalException ArithmeticError Exception BaseException",
    ),
    (
        "decimal.Subnormal",
        "decimal.Subnormal decimal.DecimalException ArithmeticError Exception BaseException",
    ),
    (
        "decimal.Underflow",
        "decimal.Underflow decimal.Inexact decimal.Rounded decimal.Subnormal decimal.DecimalException ArithmeticError Exception BaseException",
    ),
    (
        "doctest.DocTestFailure",
        "doctest.DocTestFailure Exception BaseException",
    ),
    (
        "doctest.UnexpectedException",
        "doctest.UnexpectedException Exception BaseException",
    ),
    (
        "email.errors.BoundaryError",
        "email.errors.BoundaryError email.errors.MessageParseError email.errors.MessageError Exception BaseException",
    ),
    (
        "email.errors.CharsetError",
        "email.errors.CharsetError email.errors.MessageError Exception BaseException",
    ),
    (
        "email.errors.CloseBoundaryNotFoundDefect",
        "email.errors.CloseBoundaryNotFoundDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.FirstHeaderLineIsContinuationDefect",
        "email.errors.FirstHeaderLineIsContinuationDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.HeaderDefect",
        "email.errors.HeaderDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.HeaderMissingRequiredValue",
        "email.errors.HeaderMissingRequiredValue email.errors.HeaderDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.HeaderParseError",
        "email.errors.HeaderParseError email.errors.MessageParseError email.errors.MessageError Exception BaseException",
    ),
    (
        "email.errors.HeaderWriteError",
        "email.errors.HeaderWriteError email.errors.MessageError Exception BaseException",
    ),
    (
        "email.errors.InvalidBase64CharactersDefect",
        "email.errors.InvalidBase64CharactersDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.InvalidBase64LengthDefect",
        "email.errors.InvalidBase64LengthDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.InvalidBase64PaddingDefect",
        "email.errors.InvalidBase64PaddingDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.InvalidDateDefect",
        "email.errors.InvalidDateDefect email.errors.HeaderDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.InvalidHeaderDefect",
        "email.errors.InvalidHeaderDefect email.errors.HeaderDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.InvalidMultipartContentTransferEncodingDefect",
        "email.errors.InvalidMultipartContentTransferEncodingDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.MalformedHeaderDefect",
        "email.errors.MissingHeaderBodySeparatorDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.MessageDefect",
        "email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.MessageError",
        "email.errors.MessageError Exception BaseException",
    ),
    (
        "email.errors.MessageParseError",
        "email.errors.MessageParseError email.errors.MessageError Exception BaseException",
    ),
    (
        "email.errors.MisplacedEnvelopeHeaderDefect",
        "email.errors.MisplacedEnvelopeHeaderDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.MissingHeaderBodySeparatorDefect",
        "email.errors.MissingHeaderBodySeparatorDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.MultipartConversionError",
        "email.errors.MultipartConversionError email.errors.MessageError TypeError Exception BaseException",
    ),
    (
        "email.errors.MultipartInvariantViolationDefect",
        "email.errors.MultipartInvariantViolationDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.NoBoundaryInMultipartDefect",
        "email.errors.NoBoundaryInMultipartDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.NonASCIILocalPartDefect",
        "email.errors.NonASCIILocalPartDefect email.errors.HeaderDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.NonPrintableDefect",
        "email.errors.NonPrintableDefect email.errors.HeaderDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.ObsoleteHeaderDefect",
        "email.errors.ObsoleteHeaderDefect email.errors.HeaderDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.StartBoundaryNotFoundDefect",
        "email.errors.StartBoundaryNotFoundDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.errors.UndecodableBytesDefect",
        "email.errors.UndecodableBytesDefect email.errors.MessageDefect ValueError Exception BaseException",
    ),
    (
        "email.generator.HeaderWriteError",
        "email.errors.HeaderWriteError email.errors.MessageError Exception BaseException",
    ),
    (
        "email.header.HeaderParseError",
        "email.errors.HeaderParseError email.errors.MessageParseError email.errors.MessageError Exception BaseException",
    ),
    (
        "encodings.CodecRegistryError",
        "encodings.CodecRegistryError LookupError SystemError Exception BaseException",
    ),
    ("ftplib.Error", "ftplib.Error Exception BaseException"),
    (
        "ftplib.error_perm",
        "ftplib.error_perm ftplib.Error Exception BaseException",
    ),
    (
        "ftplib.error_proto",
        "ftplib.error_proto ftplib.Error Exception BaseException",
    ),
    (
        "ftplib.error_reply",
        "ftplib.error_reply ftplib.Error Exception BaseException",
    ),
    (
        "ftplib.error_temp",
        "ftplib.error_temp ftplib.Error Exception BaseException",
    ),
    (
        "getopt.GetoptError",
        "getopt.GetoptError Exception BaseException",
    ),
    ("getopt.error", "getopt.GetoptError Exception BaseException"),
    (
        "getpass.GetPassWarning",
        "getpass.GetPassWarning UserWarning Warning Exception BaseException",
    ),
    (
        "graphlib.CycleError",
        "graphlib.CycleError ValueError Exception BaseException",
    ),
    (
        "gzip.BadGzipFile",
        "gzip.BadGzipFile OSError Exception BaseException",
    ),
    (
        "http.client.BadStatusLine",
        "http.client.BadStatusLine http.client.HTTPException Exception BaseException",
    ),
    (
        "http.client.CannotSendHeader",
        "http.client.CannotSendHeader http.client.ImproperConnectionState http.client.HTTPException Exception BaseException",
    ),
    (
        "http.client.CannotSendRequest",
        "http.client.CannotSendRequest http.client.ImproperConnectionState http.client.HTTPException Exception BaseException",
    ),
    (
        "http.client.HTTPException",
        "http.client.HTTPException Exception BaseException",
    ),
    (
        "http.client.ImproperConnectionState",
        "http.client.ImproperConnectionState http.client.HTTPException Exception BaseException",
    ),
    (
        "http.client.IncompleteRead",
        "http.client.IncompleteRead http.client.HTTPException Exception BaseException",
    ),
    (
        "http.client.InvalidURL",
        "http.client.InvalidURL http.client.HTTPException Exception BaseException",
    ),
    (
        "http.client.LineTooLong",
        "http.client.LineTooLong http.client.HTTPException Exception BaseException",
    ),
    (
        "http.client.NotConnected",
        "http.client.NotConnected http.client.HTTPException Exception BaseException",
    ),
    (
        "http.client.RemoteDisconnected",
        "http.client.RemoteDisconnected ConnectionResetError ConnectionError OSError http.client.BadStatusLine http.client.HTTPException Exception BaseException",
    ),
    (
        "http.client.ResponseNotReady",
        "http.client.ResponseNotReady http.client.ImproperConnectionState http.client.HTTPException Exception BaseException",
    ),
    (
        "http.client.UnimplementedFileMode",
        "http.client.UnimplementedFileMode http.client.HTTPException Exception BaseException",
    ),
    (
        "http.client.UnknownProtocol",
        "http.client.UnknownProtocol http.client.HTTPException Exception BaseException",
    ),
    (
        "http.client.UnknownTransferEncoding",
        "http.client.UnknownTransferEncoding http.client.HTTPException Exception BaseException",
    ),
    (
        "http.client.error",
        "http.client.HTTPException Exception BaseException",
    ),
    (
        "http.cookiejar.LoadError",
        "http.cookiejar.LoadError OSError Exception BaseException",
    ),
    (
        "http.cookies.CookieError",
        "http.cookies.CookieError Exception BaseException",
    ),
    (
        "importlib.metadata.PackageNotFoundError",
        "importlib.metadata.PackageNotFoundError ModuleNotFoundError ImportError Exception BaseException",
    ),
    (
        "importlib.resources.abc.TraversalError",
        "importlib.resources.abc.TraversalError Exception BaseException",
    ),
    (
        "inspect.ClassFoundException",
        "inspect.ClassFoundException Exception BaseException",
    ),
    (
        "inspect.EndOfBlock",
        "inspect.EndOfBlock Exception BaseException",
    ),
    (
        "io.BlockingIOError",
        "BlockingIOError OSError Exception BaseException",
    ),
    (
        "io.UnsupportedOperation",
        "io.UnsupportedOperation OSError ValueError Exception BaseException",
    ),
    (
        "ipaddress.AddressValueError",
        "ipaddress.AddressValueError ValueError Exception BaseException",
    ),
    (
        "ipaddress.NetmaskValueError",
        "ipaddress.NetmaskValueError ValueError Exception BaseException",
    ),
    (
        "json.JSONDecodeError",
        "json.decoder.JSONDecodeError ValueError Exception BaseException",
    ),
    (
        "json.decoder.JSONDecodeError",
        "json.decoder.JSONDecodeError ValueError Exception BaseException",
    ),
    ("locale.Error", "locale.Error Exception BaseException"),
    ("lzma.LZMAError", "_lzma.LZMAError Exception BaseException"),
    ("mailbox.Error", "mailbox.Error Exception BaseException"),
    (
        "mailbox.ExternalClashError",
        "mailbox.ExternalClashError mailbox.Error Exception BaseException",
    ),
    (
        "mailbox.FormatError",
        "mailbox.FormatError mailbox.Error Exception BaseException",
    ),
    (
        "mailbox.NoSuchMailboxError",
        "mailbox.NoSuchMailboxError mailbox.Error Exception BaseException",
    ),
    (
        "mailbox.NotEmptyError",
        "mailbox.NotEmptyError mailbox.Error Exception BaseException",
    ),
    ("mmap.error", "OSError Exception BaseException"),
    (
        "multiprocessing.AuthenticationError",
        "multiprocessing.context.AuthenticationError multiprocessing.context.ProcessError Exception BaseException",
    ),
    (
        "multiprocessing.BufferTooShort",
        "multiprocessing.context.BufferTooShort multiprocessing.context.ProcessError Exception BaseException",
    ),
    (
        "multiprocessing.ProcessError",
        "multiprocessing.context.ProcessError Exception BaseException",
    ),
    (
        "multiprocessing.TimeoutError",
        "multiprocessing.context.TimeoutError multiprocessing.context.ProcessError Exception BaseException",
    ),
    (
        "multiprocessing.connection.AuthenticationError",
        "multiprocessing.context.AuthenticationError multiprocessing.context.ProcessError Exception BaseException",
    ),
    (
        "multiprocessing.connection.BufferTooShort",
        "multiprocessing.context.BufferTooShort multiprocessing.context.ProcessError Exception BaseException",
    ),
    (
        "multiprocessing.context.AuthenticationError",
        "multiprocessing.context.AuthenticationError multiprocessing.context.ProcessError Exception BaseException",
    ),
    (
        "multiprocessing.context.BufferTooShort",
        "multiprocessing.context.BufferTooShort multiprocessing.context.ProcessError Exception BaseException",
    ),
    (
        "multiprocessing.context.ProcessError",
        "multiprocessing.context.ProcessError Exception BaseException",
    ),
    (
        "multiprocessing.context.TimeoutError",
        "multiprocessing.context.TimeoutError multiprocessing.context.ProcessError Exception BaseException",
    ),
    (
        "multiprocessing.managers.ProcessError",
        "multiprocessing.context.ProcessError Exception BaseException",
    ),
    (
        "multiprocessing.managers.RemoteError",
        "multiprocessing.managers.RemoteError Exception BaseException",
    ),
    (
        "multiprocessing.pool.MaybeEncodingError",
        "multiprocessing.pool.MaybeEncodingError Exception BaseException",
    ),
    (
        "multiprocessing.pool.RemoteTraceback",
        "multiprocessing.pool.RemoteTraceback Exception BaseException",
    ),
    (
        "multiprocessing.pool.TimeoutError",
        "multiprocessing.context.TimeoutError multiprocessing.context.ProcessError Exception BaseException",
    ),
    (
        "multiprocessing.queues.Empty",
        "_queue.Empty Exception BaseException",
    ),
    (
        "multiprocessing.queues.Full",
        "queue.Full Exception BaseException",
    ),
    (
        "multiprocessing.resource_tracker.ReentrantCallError",
        "multiprocessing.resource_tracker.ReentrantCallError RuntimeError Exception BaseException",
    ),
    (
        "netrc.NetrcParseError",
        "netrc.NetrcParseError Exception BaseException",
    ),
    (
        "optparse.AmbiguousOptionError",
        "optparse.AmbiguousOptionError optparse.BadOptionError optparse.OptParseError Exception BaseException",
    ),
    (
        "optparse.BadOptionError",
        "optparse.BadOptionError optparse.OptParseError Exception BaseException",
    ),
    (
        "optparse.OptParseError",
        "optparse.OptParseError Exception BaseException",
    ),
    (
        "optparse.OptionConflictError",
        "optparse.OptionConflictError optparse.OptionError optparse.OptParseError Exception BaseException",
    ),
    (
        "optparse.OptionError",
        "optparse.OptionError optparse.OptParseError Exception BaseException",
    ),
    (
        "optparse.OptionValueError",
        "optparse.OptionValueError optparse.OptParseError Exception BaseException",
    ),
    ("os.error", "OSError Exception BaseException"),
    (
        "pathlib.UnsupportedOperation",
        "pathlib._abc.UnsupportedOperation NotImplementedError RuntimeError Exception BaseException",
    ),
    ("pdb.Restart", "pdb.Restart Exception BaseException"),
    (
        "pickle.PickleError",
        "_pickle.PickleError Exception BaseException",
    ),
    (
        "pickle.PicklingError",
        "_pickle.PicklingError _pickle.PickleError Exception BaseException",
    ),
    (
        "pickle.UnpicklingError",
        "_pickle.UnpicklingError _pickle.PickleError Exception BaseException",
    ),
    (
        "plistlib.InvalidFileException",
        "plistlib.InvalidFileException ValueError Exception BaseException",
    ),
    (
        "poplib.error_proto",
        "poplib.error_proto Exception BaseException",
    ),
    ("posix.error", "OSError Exception BaseException"),
    (
        "py_compile.PyCompileError",
        "py_compile.PyCompileError Exception BaseException",
    ),
    (
        "pydoc.ErrorDuringImport",
        "pydoc.ErrorDuringImport Exception BaseException",
    ),
    ("queue.Empty", "_queue.Empty Exception BaseException"),
    ("queue.Full", "queue.Full Exception BaseException"),
    ("queue.ShutDown", "queue.ShutDown Exception BaseException"),
    ("re.PatternError", "re.PatternError Exception BaseException"),
    ("re.error", "re.PatternError Exception BaseException"),
    ("resource.error", "OSError Exception BaseException"),
    ("select.error", "OSError Exception BaseException"),
    (
        "shutil.Error",
        "shutil.Error OSError Exception BaseException",
    ),
    (
        "shutil.ExecError",
        "shutil.ExecError OSError Exception BaseException",
    ),
    (
        "shutil.ReadError",
        "shutil.ReadError OSError Exception BaseException",
    ),
    (
        "shutil.RegistryError",
        "shutil.RegistryError Exception BaseException",
    ),
    (
        "shutil.SameFileError",
        "shutil.SameFileError shutil.Error OSError Exception BaseException",
    ),
    (
        "shutil.SpecialFileError",
        "shutil.SpecialFileError OSError Exception BaseException",
    ),
    (
        "signal.ItimerError",
        "signal.ItimerError OSError Exception BaseException",
    ),
    (
        "smtplib.SMTPAuthenticationError",
        "smtplib.SMTPAuthenticationError smtplib.SMTPResponseException smtplib.SMTPException OSError Exception BaseException",
    ),
    (
        "smtplib.SMTPConnectError",
        "smtplib.SMTPConnectError smtplib.SMTPResponseException smtplib.SMTPException OSError Exception BaseException",
    ),
    (
        "smtplib.SMTPDataError",
        "smtplib.SMTPDataError smtplib.SMTPResponseException smtplib.SMTPException OSError Exception BaseException",
    ),
    (
        "smtplib.SMTPException",
        "smtplib.SMTPException OSError Exception BaseException",
    ),
    (
        "smtplib.SMTPHeloError",
        "smtplib.SMTPHeloError smtplib.SMTPResponseException smtplib.SMTPException OSError Exception BaseException",
    ),
    (
        "smtplib.SMTPNotSupportedError",
        "smtplib.SMTPNotSupportedError smtplib.SMTPException OSError Exception BaseException",
    ),
    (
        "smtplib.SMTPRecipientsRefused",
        "smtplib.SMTPRecipientsRefused smtplib.SMTPException OSError Exception BaseException",
    ),
    (
        "smtplib.SMTPResponseException",
        "smtplib.SMTPResponseException smtplib.SMTPException OSError Exception BaseException",
    ),
    (
        "smtplib.SMTPSenderRefused",
        "smtplib.SMTPSenderRefused smtplib.SMTPResponseException smtplib.SMTPException OSError Exception BaseException",
    ),
    (
        "smtplib.SMTPServerDisconnected",
        "smtplib.SMTPServerDisconnected smtplib.SMTPException OSError Exception BaseException",
    ),
    ("socket.error", "OSError Exception BaseException"),
    (
        "socket.gaierror",
        "socket.gaierror OSError Exception BaseException",
    ),
    (
        "socket.herror",
        "socket.herror OSError Exception BaseException",
    ),
    (
        "socket.timeout",
        "TimeoutError OSError Exception BaseException",
    ),
    (
        "sqlite3.DataError",
        "sqlite3.DataError sqlite3.DatabaseError sqlite3.Error Exception BaseException",
    ),
    (
        "sqlite3.DatabaseError",
        "sqlite3.DatabaseError sqlite3.Error Exception BaseException",
    ),
    ("sqlite3.Error", "sqlite3.Error Exception BaseException"),
    (
        "sqlite3.IntegrityError",
        "sqlite3.IntegrityError sqlite3.DatabaseError sqlite3.Error Exception BaseException",
    ),
    (
        "sqlite3.InterfaceError",
        "sqlite3.InterfaceError sqlite3.Error Exception BaseException",
    ),
    (
        "sqlite3.InternalError",
        "sqlite3.InternalError sqlite3.DatabaseError sqlite3.Error Exception BaseException",
    ),
    (
        "sqlite3.NotSupportedError",
        "sqlite3.NotSupportedError sqlite3.DatabaseError sqlite3.Error Exception BaseException",
    ),
    (
        "sqlite3.OperationalError",
        "sqlite3.OperationalError sqlite3.DatabaseError sqlite3.Error Exception BaseException",
    ),
    (
        "sqlite3.ProgrammingError",
        "sqlite3.ProgrammingError sqlite3.DatabaseError sqlite3.Error Exception BaseException",
    ),
    ("sqlite3.Warning", "sqlite3.Warning Exception BaseException"),
    (
        "sqlite3.dbapi2.DataError",
        "sqlite3.DataError sqlite3.DatabaseError sqlite3.Error Exception BaseException",
    ),
    (
        "sqlite3.dbapi2.DatabaseError",
        "sqlite3.DatabaseError sqlite3.Error Exception BaseException",
    ),
    (
        "sqlite3.dbapi2.Error",
        "sqlite3.Error Exception BaseException",
    ),
    (
        "sqlite3.dbapi2.IntegrityError",
        "sqlite3.IntegrityError sqlite3.DatabaseError sqlite3.Error Exception BaseException",
    ),
    (
        "sqlite3.dbapi2.InterfaceError",
        "sqlite3.InterfaceError sqlite3.Error Exception BaseException",
    ),
    (
        "sqlite3.dbapi2.InternalError",
        "sqlite3.InternalError sqlite3.DatabaseError sqlite3.Error Exception BaseException",
    ),
    (
        "sqlite3.dbapi2.NotSupportedError",
        "sqlite3.NotSupportedError sqlite3.DatabaseError sqlite3.Error Exception BaseException",
    ),
    (
        "sqlite3.dbapi2.OperationalError",
        "sqlite3.OperationalError sqlite3.DatabaseError sqlite3.Error Exception BaseException",
    ),
    (
        "sqlite3.dbapi2.ProgrammingError",
        "sqlite3.ProgrammingError sqlite3.DatabaseError sqlite3.Error Exception BaseException",
    ),
    (
        "sqlite3.dbapi2.Warning",
        "sqlite3.Warning Exception BaseException",
    ),
    (
        "ssl.CertificateError",
        "ssl.SSLCertVerificationError ssl.SSLError OSError ValueError Exception BaseException",
    ),
    (
        "ssl.SSLCertVerificationError",
        "ssl.SSLCertVerificationError ssl.SSLError OSError ValueError Exception BaseException",
    ),
    (
        "ssl.SSLEOFError",
        "ssl.SSLEOFError ssl.SSLError OSError Exception BaseException",
    ),
    (
        "ssl.SSLError",
        "ssl.SSLError OSError Exception BaseException",
    ),
    (
        "ssl.SSLSyscallError",
        "ssl.SSLSyscallError ssl.SSLError OSError Exception BaseException",
    ),
    (
        "ssl.SSLWantReadError",
        "ssl.SSLWantReadError ssl.SSLError OSError Exception BaseException",
    ),
    (
        "ssl.SSLWantWriteError",
        "ssl.SSLWantWriteError ssl.SSLError OSError Exception BaseException",
    ),
    (
        "ssl.SSLZeroReturnError",
        "ssl.SSLZeroReturnError ssl.SSLError OSError Exception BaseException",
    ),
    ("ssl.socket_error", "OSError Exception BaseException"),
    (
        "statistics.StatisticsError",
        "statistics.StatisticsError ValueError Exception BaseException",
    ),
    ("struct.error", "struct.error Exception BaseException"),
    (
        "subprocess.CalledProcessError",
        "subprocess.CalledProcessError subprocess.SubprocessError Exception BaseException",
    ),
    (
        "subprocess.SubprocessError",
        "subprocess.SubprocessError Exception BaseException",
    ),
    (
        "subprocess.TimeoutExpired",
        "subprocess.TimeoutExpired subprocess.SubprocessError Exception BaseException",
    ),
    (
        "tabnanny.NannyNag",
        "tabnanny.NannyNag Exception BaseException",
    ),
    (
        "tarfile.AbsoluteLinkError",
        "tarfile.AbsoluteLinkError tarfile.FilterError tarfile.TarError Exception BaseException",
    ),
    (
        "tarfile.AbsolutePathError",
        "tarfile.AbsolutePathError tarfile.FilterError tarfile.TarError Exception BaseException",
    ),
    (
        "tarfile.CompressionError",
        "tarfile.CompressionError tarfile.TarError Exception BaseException",
    ),
    (
        "tarfile.EOFHeaderError",
        "tarfile.EOFHeaderError tarfile.HeaderError tarfile.TarError Exception BaseException",
    ),
    (
        "tarfile.EmptyHeaderError",
        "tarfile.EmptyHeaderError tarfile.HeaderError tarfile.TarError Exception BaseException",
    ),
    (
        "tarfile.ExtractError",
        "tarfile.ExtractError tarfile.TarError Exception BaseException",
    ),
    (
        "tarfile.FilterError",
        "tarfile.FilterError tarfile.TarError Exception BaseException",
    ),
    (
        "tarfile.HeaderError",
        "tarfile.HeaderError tarfile.TarError Exception BaseException",
    ),
    (
        "tarfile.InvalidHeaderError",
        "tarfile.InvalidHeaderError tarfile.HeaderError tarfile.TarError Exception BaseException",
    ),
    (
        "tarfile.LinkFallbackError",
        "tarfile.LinkFallbackError tarfile.FilterError tarfile.TarError Exception BaseException",
    ),
    (
        "tarfile.LinkOutsideDestinationError",
        "tarfile.LinkOutsideDestinationError tarfile.FilterError tarfile.TarError Exception BaseException",
    ),
    (
        "tarfile.OutsideDestinationError",
        "tarfile.OutsideDestinationError tarfile.FilterError tarfile.TarError Exception BaseException",
    ),
    (
        "tarfile.ReadError",
        "tarfile.ReadError tarfile.TarError Exception BaseException",
    ),
    (
        "tarfile.SpecialFileError",
        "tarfile.SpecialFileError tarfile.FilterError tarfile.TarError Exception BaseException",
    ),
    (
        "tarfile.StreamError",
        "tarfile.StreamError tarfile.TarError Exception BaseException",
    ),
    (
        "tarfile.SubsequentHeaderError",
        "tarfile.SubsequentHeaderError tarfile.HeaderError tarfile.TarError Exception BaseException",
    ),
    (
        "tarfile.TarError",
        "tarfile.TarError Exception BaseException",
    ),
    (
        "tarfile.TruncatedHeaderError",
        "tarfile.TruncatedHeaderError tarfile.HeaderError tarfile.TarError Exception BaseException",
    ),
    ("termios.error", "termios.error Exception BaseException"),
    (
        "threading.BrokenBarrierError",
        "threading.BrokenBarrierError RuntimeError Exception BaseException",
    ),
    (
        "threading.ThreadError",
        "RuntimeError Exception BaseException",
    ),
    (
        "tokenize.TokenError",
        "tokenize.TokenError Exception BaseException",
    ),
    (
        "tomllib.TOMLDecodeError",
        "tomllib.TOMLDecodeError ValueError Exception BaseException",
    ),
    (
        "unittest.SkipTest",
        "unittest.case.SkipTest Exception BaseException",
    ),
    (
        "unittest.case.SkipTest",
        "unittest.case.SkipTest Exception BaseException",
    ),
    (
        "unittest.mock.InvalidSpecError",
        "unittest.mock.InvalidSpecError Exception BaseException",
    ),
    (
        "urllib.error.ContentTooShortError",
        "urllib.error.ContentTooShortError urllib.error.URLError OSError Exception BaseException",
    ),
    (
        "urllib.error.HTTPError",
        "urllib.error.HTTPError urllib.error.URLError OSError Exception BaseException",
    ),
    (
        "urllib.error.URLError",
        "urllib.error.URLError OSError Exception BaseException",
    ),
    (
        "urllib.request.ContentTooShortError",
        "urllib.error.ContentTooShortError urllib.error.URLError OSError Exception BaseException",
    ),
    (
        "urllib.request.HTTPError",
        "urllib.error.HTTPError urllib.error.URLError OSError Exception BaseException",
    ),
    (
        "urllib.request.URLError",
        "urllib.error.URLError OSError Exception BaseException",
    ),
    ("wave.Error", "wave.Error Exception BaseException"),
    (
        "webbrowser.Error",
        "webbrowser.Error Exception BaseException",
    ),
    (
        "wsgiref.validate.WSGIWarning",
        "wsgiref.validate.WSGIWarning Warning Exception BaseException",
    ),
    (
        "xml.dom.DOMException",
        "xml.dom.DOMException Exception BaseException",
    ),
    (
        "xml.dom.DomstringSizeErr",
        "xml.dom.DomstringSizeErr xml.dom.DOMException Exception BaseException",
    ),
    (
        "xml.dom.HierarchyRequestErr",
        "xml.dom.HierarchyRequestErr xml.dom.DOMException Exception BaseException",
    ),
    (
        "xml.dom.IndexSizeErr",
        "xml.dom.IndexSizeErr xml.dom.DOMException Exception BaseException",
    ),
    (
        "xml.dom.InuseAttributeErr",
        "xml.dom.InuseAttributeErr xml.dom.DOMException Exception BaseException",
    ),
    (
        "xml.dom.InvalidAccessErr",
        "xml.dom.InvalidAccessErr xml.dom.DOMException Exception BaseException",
    ),
    (
        "xml.dom.InvalidCharacterErr",
        "xml.dom.InvalidCharacterErr xml.dom.DOMException Exception BaseException",
    ),
    (
        "xml.dom.InvalidModificationErr",
        "xml.dom.InvalidModificationErr xml.dom.DOMException Exception BaseException",
    ),
    (
        "xml.dom.InvalidStateErr",
        "xml.dom.InvalidStateErr xml.dom.DOMException Exception BaseException",
    ),
    (
        "xml.dom.NamespaceErr",
        "xml.dom.NamespaceErr xml.dom.DOMException Exception BaseException",
    ),
    (
        "xml.dom.NoDataAllowedErr",
        "xml.dom.NoDataAllowedErr xml.dom.DOMException Exception BaseException",
    ),
    (
        "xml.dom.NoModificationAllowedErr",
        "xml.dom.NoModificationAllowedErr xml.dom.DOMException Exception BaseException",
    ),
    (
        "xml.dom.NotFoundErr",
        "xml.dom.NotFoundErr xml.dom.DOMException Exception BaseException",
    ),
    (
        "xml.dom.NotSupportedErr",
        "xml.dom.NotSupportedErr xml.dom.DOMException Exception BaseException",
    ),
    (
        "xml.dom.SyntaxErr",
        "xml.dom.SyntaxErr xml.dom.DOMException Exception BaseException",
    ),
    (
        "xml.dom.ValidationErr",
        "xml.dom.ValidationErr xml.dom.DOMException Exception BaseException",
    ),
    (
        "xml.dom.WrongDocumentErr",
        "xml.dom.WrongDocumentErr xml.dom.DOMException Exception BaseException",
    ),
    (
        "xml.dom.expatbuilder.ParseEscape",
        "xml.dom.expatbuilder.ParseEscape Exception BaseException",
    ),
    (
        "xml.etree.ElementInclude.FatalIncludeError",
        "xml.etree.ElementInclude.FatalIncludeError SyntaxError Exception BaseException",
    ),
    (
        "xml.etree.ElementInclude.LimitedRecursiveIncludeError",
        "xml.etree.ElementInclude.LimitedRecursiveIncludeError xml.etree.ElementInclude.FatalIncludeError SyntaxError Exception BaseException",
    ),
    (
        "xml.etree.ElementTree.ParseError",
        "xml.etree.ElementTree.ParseError SyntaxError Exception BaseException",
    ),
    (
        "xml.etree.cElementTree.ParseError",
        "xml.etree.ElementTree.ParseError SyntaxError Exception BaseException",
    ),
    (
        "xml.parsers.expat.ExpatError",
        "xml.parsers.expat.ExpatError Exception BaseException",
    ),
    (
        "xml.parsers.expat.error",
        "xml.parsers.expat.ExpatError Exception BaseException",
    ),
    (
        "xml.sax.SAXException",
        "xml.sax._exceptions.SAXException Exception BaseException",
    ),
    (
        "xml.sax.SAXNotRecognizedException",
        "xml.sax._exceptions.SAXNotRecognizedException xml.sax._exceptions.SAXException Exception BaseException",
    ),
    (
        "xml.sax.SAXNotSupportedException",
        "xml.sax._exceptions.SAXNotSupportedException xml.sax._exceptions.SAXException Exception BaseException",
    ),
    (
        "xml.sax.SAXParseException",
        "xml.sax._exceptions.SAXParseException xml.sax._exceptions.SAXException Exception BaseException",
    ),
    (
        "xml.sax.SAXReaderNotAvailable",
        "xml.sax._exceptions.SAXReaderNotAvailable xml.sax._exceptions.SAXNotSupportedException xml.sax._exceptions.SAXException Exception BaseException",
    ),
    (
        "xml.sax.expatreader.SAXException",
        "xml.sax._exceptions.SAXException Exception BaseException",
    ),
    (
        "xml.sax.expatreader.SAXNotRecognizedException",
        "xml.sax._exceptions.SAXNotRecognizedException xml.sax._exceptions.SAXException Exception BaseException",
    ),
    (
        "xml.sax.expatreader.SAXNotSupportedException",
        "xml.sax._exceptions.SAXNotSupportedException xml.sax._exceptions.SAXException Exception BaseException",
    ),
    (
        "xml.sax.expatreader.SAXParseException",
        "xml.sax._exceptions.SAXParseException xml.sax._exceptions.SAXException Exception BaseException",
    ),
    (
        "xml.sax.expatreader.SAXReaderNotAvailable",
        "xml.sax._exceptions.SAXReaderNotAvailable xml.sax._exceptions.SAXNotSupportedException xml.sax._exceptions.SAXException Exception BaseException",
    ),
    (
        "xml.sax.xmlreader.SAXNotRecognizedException",
        "xml.sax._exceptions.SAXNotRecognizedException xml.sax._exceptions.SAXException Exception BaseException",
    ),
    (
        "xml.sax.xmlreader.SAXNotSupportedException",
        "xml.sax._exceptions.SAXNotSupportedException xml.sax._exceptions.SAXException Exception BaseException",
    ),
    (
        "xmlrpc.client.Error",
        "xmlrpc.client.Error Exception BaseException",
    ),
    (
        "xmlrpc.client.Fault",
        "xmlrpc.client.Fault xmlrpc.client.Error Exception BaseException",
    ),
    (
        "xmlrpc.client.ProtocolError",
        "xmlrpc.client.ProtocolError xmlrpc.client.Error Exception BaseException",
    ),
    (
        "xmlrpc.client.ResponseError",
        "xmlrpc.client.ResponseError xmlrpc.client.Error Exception BaseException",
    ),
    (
        "xmlrpc.server.Fault",
        "xmlrpc.client.Fault xmlrpc.client.Error Exception BaseException",
    ),
    (
        "zipapp.ZipAppError",
        "zipapp.ZipAppError ValueError Exception BaseException",
    ),
    (
        "zipfile.BadZipFile",
        "zipfile.BadZipFile Exception BaseException",
    ),
    (
        "zipfile.BadZipfile",
        "zipfile.BadZipFile Exception BaseException",
    ),
    (
        "zipfile.LargeZipFile",
        "zipfile.LargeZipFile Exception BaseException",
    ),
    (
        "zipfile.error",
        "zipfile.BadZipFile Exception BaseException",
    ),
    (
        "zipimport.ZipImportError",
        "zipimport.ZipImportError ImportError Exception BaseException",
    ),
    ("zlib.error", "zlib.error Exception BaseException"),
    (
        "zoneinfo.InvalidTZPathWarning",
        "zoneinfo._tzpath.InvalidTZPathWarning RuntimeWarning Warning Exception BaseException",
    ),
    (
        "zoneinfo.ZoneInfoNotFoundError",
        "zoneinfo._common.ZoneInfoNotFoundError KeyError LookupError Exception BaseException",
    ),
];

/// The classes of the exception `name` names (`urllib.error.HTTPError`),
/// itself first.
pub fn stdlib_exception(name: &str) -> Option<impl Iterator<Item = &'static str> + Clone> {
    let i = STDLIB_EXCEPTIONS
        .binary_search_by_key(&name, |(n, _)| *n)
        .ok()?;
    Some(STDLIB_EXCEPTIONS[i].1.split(' '))
}

/// Modules of the standard library that have exceptions with a constructor
/// or a text of their own.
const OWN_TEXT: &[&str] = &[
    "argparse.ArgumentError",
    "asyncio.",
    "calendar.",
    "configparser.",
    "doctest.",
    "email.",
    "getopt.",
    "http.",
    "importlib.",
    "json.",
    "multiprocessing.",
    "netrc.",
    "optparse.",
    "plistlib.",
    "py_compile.",
    "pydoc.",
    "re.",
    "smtplib.",
    "ssl.",
    "subprocess.",
    "tabnanny.",
    "tarfile.",
    "urllib.",
    "xml.",
    "xmlrpc.",
];

/// Whether the exception `name` names is made as `Exception` is and keeps
/// its text: `str(e)` is that of its argument (`zipfile.BadZipFile("x")`).
pub fn has_plain_text(name: &str) -> bool {
    let Some(mut classes) = stdlib_exception(name) else {
        return false;
    };
    let own = |c: &str| OWN_TEXT.iter().any(|m| c.starts_with(m));
    !classes.any(|c| own(c) || matches!(c, "OSError" | "KeyError"))
}
