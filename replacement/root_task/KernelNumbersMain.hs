-- | `check-kernel-numbers TABLE PARENT IMAGE [REPORT]`: the tasks and queues that the words IMAGE changes against PARENT
-- create, and with REPORT whether its rows allow them.
module Main (main) where

import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import Replacement.RootTask.KernelNumbers
import System.Environment (getArgs)
import System.Exit (exitFailure)

main :: IO ()
main = getArgs >>= \arguments -> case arguments of
  table : parentPath : imagePath : rest | length rest <= 1 -> do
    rows <- either fail pure . parseRows =<< readFile table
    parent <- B.readFile parentPath
    image <- B.readFile imagePath
    let found = creations image (changesBetween parent image)
    forM_ found print
    let refused = case rest of
          [report] -> refusals rows report found
          _ -> clashes rows
    mapM_ putStrLn refused
    unless (null refused) exitFailure
  _ -> fail "usage: check-kernel-numbers TABLE PARENT IMAGE [REPORT]"
