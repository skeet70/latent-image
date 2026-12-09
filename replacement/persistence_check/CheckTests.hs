-- | persistence-check-tests c1 C1_ELF
--   persistence-check-tests controls BASE_ELF REFUSED STUB_CALL LINKER_SYMBOL LITERAL VENEER
--
-- `c1`: the C1 bank references no device writer except through a refusing binding and links
-- every persistence guard.
-- `controls`: the base bank (the same sources without the refusing bindings) and five linked
-- controls, each adding one reference shape, are judged as expected.
module Main (main) where

import ArmElf (parseElf)
import Control.Monad (unless)
import qualified Data.ByteString as B
import Data.List (isInfixOf)
import Replacement.PersistenceCheck
import System.Environment (getArgs)
import System.Exit (exitFailure)
import System.IO (hPutStrLn, stderr)

main :: IO ()
main = do
  args <- getArgs
  case args of
    ["c1", c1] -> do
      report <- load c1
      check "C1 image references a device writer outside a refusing binding" (not (reportFailed report))
      check "C1 image keeps the backup-write stub referenced" (null (reportLiveStubs report))
      check ("C1 image lacks persistence guards: " ++ unwords (missingGuards report)) (null (missingGuards report))
      check ("C1 backup admissions differ from " ++ show backupAdmitted ++ ": " ++ show (reportBackupAdmitted report))
        (reportBackupAdmitted report == Just backupAdmitted)
    ["controls", base, refused, stubCall, linkerSymbol, literal, veneer] -> do
      baseReport <- load base
      check "base bank: the live backup-write path is refused" (reportFailed baseReport)
      check "base bank links no persistence guard" (all (\(_, _, linked) -> linked == Nothing) (reportGuards baseReport) && reportBackupAdmitted baseReport == Nothing)
      check "base bank: the boundary stub reaches 0x6a59b8 and the file service's close reaches 0x71141c, nothing else"
        (all (\f -> null (findingRefused f) || expectedBase (writerEntry (findingWriter f)) (findingRefused f)) (reportFindings baseReport)
          && all (\entry -> refusedAt entry (const True) baseReport) [0x006a59b8, 0x0071141c])
      check "base bank: write_backup references the stub"
        (any (\(name, refs) -> name == "xm1_storage_write" && any (maybe False ("write_backup" `isInfixOf`) . referenceHolder) refs) (reportLiveStubs baseReport))
      refusedReport <- load refused
      check "refused control passes" (not (reportFailed refusedReport))
      check "refused control admits the dead stub's reference" (any (not . null . findingAdmitted) (reportFindings refusedReport))
      stubReport <- load stubCall
      check "stub-call control fails" (reportFailed stubReport)
      check "stub-call control names the caller" (any ((== "xm1_storage_write") . fst) (reportLiveStubs stubReport))
      symbolReport <- load linkerSymbol
      check "linker-symbol control fails on 0x71141c" (refusedAt 0x0071141c (const True) symbolReport)
      check "linker-symbol control lists the binding" (any (\f -> writerEntry (findingWriter f) == 0x0071141c && "file_service_after_written_close" `elem` findingSymbols f) (reportFindings symbolReport))
      literalReport <- load literal
      check "literal control fails on its word" (refusedAt 0x0071141c (\r -> referenceKind r == LiteralWord && referenceHolder r == Just "XM1_CONTROL_WRITER") literalReport)
      veneerReport <- load veneer
      check "veneer control fails on the linker thunk" (refusedAt 0x0071141c (\r -> referenceKind r == MovPair && maybe False ("Thunk" `isInfixOf`) (referenceHolder r)) veneerReport)
    _ -> hPutStrLn stderr "usage: persistence-check-tests c1 ELF | controls BASE REFUSED STUB_CALL LINKER_SYMBOL LITERAL VENEER" >> exitFailure
 where
  refusedAt entry predicate report = any (\f -> writerEntry (findingWriter f) == entry && any predicate (findingRefused f)) (reportFindings report)
  holders predicate = all (maybe False predicate . referenceHolder)
  expectedBase 0x006a59b8 refs = holders (== "xm1_storage_write") refs
  expectedBase 0x0071141c refs = holders ("after_close" `isInfixOf`) refs
  expectedBase _ _ = False

load :: FilePath -> IO Report
load path = do
  bytes <- B.readFile path
  either (\message -> failWith (path ++ ": " ++ message)) pure (parseElf bytes >>= checkImage)

check :: String -> Bool -> IO ()
check label ok = unless ok (failWith label)

failWith :: String -> IO a
failWith message = hPutStrLn stderr ("FAIL " ++ message) >> exitFailure
