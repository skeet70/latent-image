{-# LANGUAGE OverloadedStrings #-}
-- | The menu engine stack of the composed bank (#176): the linked stack is the largest per-call sum on the engine's
-- closure from `rb_menu_engine_apply` (owned depth at each retained call plus that callee's declared bound) plus the
-- owned kernel's interrupt overhead, rounded up to 64 bytes; the guard band below it is at least the largest frame
-- the closure reaches and at least 296 bytes.
module Main (main) where

import qualified ArmElf as ELF
import Control.Monad (forM_, unless, when)
import Data.Aeson (Value, eitherDecodeStrict', withObject, (.:))
import Data.Aeson.Types (Parser, parseEither)
import qualified Data.ByteString as B
import Data.List (find)
import qualified Data.Set as S
import Data.Word (Word32)
import qualified EngineStack as E
import Numeric (showHex)
import System.Environment (getArgs)
import System.Exit (exitFailure)

data Declared = Declared
  { declaredTable :: E.StackTable
  , declaredTargets :: S.Set Word32
  , declaredRetainedFrame :: Word32
  }

parseDeclared :: Value -> Parser Declared
parseDeclared value = do
  table <- E.parseStackTable value
  withObject "engine stack" (\o -> do
    bounds <- o .: "retained_bounds" >>= mapM (withObject "retained bound" (.: "target"))
    frame <- o .: "largest_retained_frame" >>= withObject "largest retained frame" (.: "bytes")
    pure (Declared table (S.fromList bounds) frame)) value

interruptBytes :: Value -> Parser Word32
interruptBytes = withObject "platform stack" $ \o -> do
  let domain name = o .: name >>= withObject "domain" (\d -> d .: "interrupt_overhead" >>= withObject "interrupt" (.: "bytes"))
  a <- domain "a"
  b <- domain "b"
  unless (a == (b :: Word32)) (fail "the two kernels' interrupt overheads differ")
  pure a

roundUp :: Word32 -> Word32 -> Word32
roundUp unit bytes = (bytes + unit - 1) `div` unit * unit

main :: IO ()
main = do
  arguments <- getArgs
  (elfPath, declaredPath, platformPath) <- case arguments of
    [elfPath, declaredPath, platformPath] -> pure (elfPath, declaredPath, platformPath)
    _ -> failWith "usage: engine-stack-gate ELF ENGINE_STACK_JSON PLATFORM_STACK_JSON"
  elf <- B.readFile elfPath >>= either failWith pure . ELF.parseElf
  declared <- B.readFile declaredPath >>= either failWith pure . (\bytes -> eitherDecodeStrict' bytes >>= parseEither parseDeclared)
  interrupt <- B.readFile platformPath >>= either failWith pure . (\bytes -> eitherDecodeStrict' bytes >>= parseEither interruptBytes)
  let code = [(ELF.sectionAddress s, ELF.sectionSize s) | s <- ELF.elfSections elf, ELF.sectionExecutable s, ELF.sectionAllocated s]
      inside address = any (\(start, size) -> start <= address && address - start < size) code
      symbol name = maybe (failWith ("no " ++ name)) (pure . ELF.symbolValue) (find ((== name) . ELF.symbolName) (ELF.elfSymbols elf))
  closure <- either (failWith . show) pure (E.stackClosure elf inside (declaredTable declared) "rb_menu_engine_apply")
  let undeclared = [target | target <- E.closureRetained closure, not (S.member target (declaredTargets declared))]
  unless (null undeclared) (failWith ("retained targets without a declared bound: " ++ unwords (map hex undeclared)))
  bottom <- symbol "__rb_menu_engine_stack_bottom"
  limit <- symbol "__rb_menu_engine_stack_limit"
  top <- symbol "__rb_menu_engine_stack_top"
  let path = E.closurePath closure
      required = E.pathBytes path + interrupt
      stack = roundUp 64 required
      ownedFrame = maximum (0 : map E.frameBytes (E.closureFrames closure))
      band = roundUp 8 (maximum [296, ownedFrame, declaredRetainedFrame declared])
  putStrLn ("engine closure: " ++ show (E.pathBytes path) ++ " bytes + interrupt " ++ show interrupt ++ " = " ++ show required
    ++ ", stack " ++ show stack ++ "; largest frame owned " ++ show ownedFrame ++ ", retained " ++ show (declaredRetainedFrame declared)
    ++ ", band " ++ show band)
  forM_ (E.pathFrames path) $ \frame -> putStrLn ("  " ++ hex (E.frameEntry frame) ++ " " ++ show (E.frameBytes frame) ++ " " ++ E.frameSymbol frame)
  when (top < limit || limit < bottom) (failWith "the engine stack's symbols are out of order")
  unless (top - limit == stack) (failWith ("the linked engine stack is " ++ show (top - limit) ++ " bytes, not " ++ show stack))
  unless (limit - bottom >= band) (failWith ("the linked guard band is " ++ show (limit - bottom) ++ " bytes, under " ++ show band))
  putStrLn "engine stack gate passed"
  where
    hex value = "0x" ++ showHex value ""

failWith :: String -> IO a
failWith message = putStrLn ("FAIL: " ++ message) >> exitFailure
